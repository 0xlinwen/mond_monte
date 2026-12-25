# PROTOCOL.md — DevStack 协作协议

状态、迁移、门禁与角色分工。方向与不变量见 `ARCHITECTURE.md`；代码瘦身清理规范见 `rules-kit/docs/runbooks/code-cleanup.md`；命令速查见 `rules-kit/base/commands.md`。
任务与协作状态以云端 `devstack server` 为唯一真相（`B-002`）；本地执行端不维护独立状态库，仅在沙箱保护的任务 `git worktree` 中读写 `.devstack-brief.md` 与 `.devstack-summary.json`。

## 角色

| 角色 | 做什么 |
| --- | --- |
| 所有者 | 定目标、改约束与红线、批准高风险决策；在面板对话中确认任务与合并 |
| 派发方（`devstack mcp`） | 查记忆与动态 AST 索引、写规划、拆派任务（含 `context_files` 与跨包 `scope`）、监督进度、组织独立审查与 `ship` 合并 |
| 本地设备桥（`devstack bridge`） | 监听云端事件、建单层沙箱任务 `worktree`、拉起执行器、跑收尾门禁、回写进度与分支、上报本机目录/知识/动态 AST 架构/模型 |
| 镜像与合并端（`devstack repohost`） | 定时同步业务仓库与 `devstack-kits` 镜像，执行结构化 `control.*` 控制指令（新建项目、改文档、合并任务） |
| 云端任务中枢（`devstack server`） | 存储转发任务、线程、审计、定时计划、随记、控制指令（`control.*`）、告警（`channel.post`）与面板数据；作为唯一鉴权与状态真相源（人走飞书限时动态码换持久会话，机器走静态 Bearer Token） |

## 状态机

```text
backlog → ready → in_progress → review ──→ done
                     │  ↑          │
                  blocked └────────┘
```

| 迁移 | 守卫 |
| --- | --- |
| `ready → in_progress` | `depends_on` 全部 `done`、租约空闲 |
| `in_progress → blocked` | 必须写明阻塞原因与种类（`input` 等信息/拍板/改 scope；`failed` 两种方案均失败） |
| `review → in_progress` | 返工：写入 `changes_requested` 审计意见（标原因标签），执行端续跑 |
| `in_progress/review → done` | 通过收尾门禁与 `approved` 审计（或符合免审类型 `auto` / `self` / `cmd` / `script`） |
| `any → cancelled` | 必须写取消原因；存在未结束任务依赖它时由服务端与派发方双重拦截 |

非法迁移直接拒绝；确需豁免审计合并（`devstack ship --skip-audit --reason "<结构化原因>"`）或处理主干基线既有失败（`basefail`）时，必须附结构化原因并写入 `rule.emit("C-007")` 留痕，其余门禁照常执行。

## 领取、单层沙箱 worktree 与并发隔离

- **单层 `git worktree` + OS 沙箱只读锁 `.git`**：`devstack bridge` 领单后在主仓创建任务专属 `git worktree`（`<stateDir>/checkouts/<任务号>`，分支 `dev/<任务号>`，基线对齐最新 `origin/main`），写入 `.devstack-brief.md` 并在操作系统写沙箱保护下（禁止子进程篡改主仓 `.git/config` 与 `.git/hooks`）直接拉起执行器。默认并发上限 `max-agents=10`，主工作区全程不被触碰。
- **并行与冲突**：互不依赖任务并行派入 `ready`；若 `scope` 与在途任务重叠，派单门禁会记录 `G-scope-overlap` 提醒冲突风险但不阻塞派发，收尾前由桥合入最新 `origin/main` 并刷新 `BaseSHA`，有冲突则退回执行端解决并重跑验证。
- **执行端交付**：只改 `scope` 内文件、优先复用既有实现（`C-017`）、跑相关测试并提交，把改动说明、`anomalies`、`durable`、`rework_addressed`（编号返工逐条对账）或 `blocked` 写入 `.devstack-summary.json`。

## 循环与程序收尾

```text
派发方下发任务 → devstack bridge 领取
  → 建单层沙箱任务 worktree + .devstack-brief.md（注入 context_files 签名、1 跳依赖签名与近似既有函数清单）
  → 执行器在 worktree 内实现、提交并写 .devstack-summary.json
  → 桥合最新 origin/main → 校验 scope/受保护路径/删测/架构与引用（B-005/B-006）→ 跑 verify 与 extra_checks → 推 dev/<任务号> → 置 review
  → 派发方拉审查简报（含新增函数全仓近似符号线索）按 low/medium/high 分层审查（medium 小补丁派发方直审，high 起独立 worktree 子代理）+ review(action="record", verdict="approved", head_sha, ship=true) 合并关单
```

- 桥实时解析 NDJSON 遥测，按阶段上报开工分段、当前步骤与 `[用时]`。
- `verify` 顺序执行、首错即停；验证或 `extra_checks` 未过、`scope` 越界、未授权删测或地图/引用失败时，桥拒绝送审并自动返修（默认最多 2 次）或置 `blocked`。
- **`basefail`**：若 `verify` 仅失败于与本任务无关且在最新 `origin/main` 重跑同样失败的既有测试，桥留痕 `C-007` 上报派发方、不退回执行者，其余门禁照常校验。
- **`auto_close: true`**：仅不改代码的只读/调研/部署任务通过验证后自动关闭；一旦改动仓库文件仍强制送审。

## 门禁、护栏与精简简报（`.kit.json` + `.devstack.json`）

DevStack 采用「一套全量程序 + 两层配置开关」隔离不同项目：
1. **套件层（`rules-kit/.kit.json`）**：声明 `code_branch_review`、`require_verify`、`allow_quiet_close`、`review_file` 等通用开关。
2. **项目层（项目根 `.devstack.json`）**：声明本仓专属 `protected_paths`、`design_paths`、`large_code_files`、`run_staticcheck`、`forbidden_patterns` 与 `policy.extra_checks`。

| 护栏 / 策略 | 作用 |
| --- | --- |
| `scope` + `auto_scope` | 测试与文档目录自动放行，其余改动不得越出 `scope` |
| `protected_paths` / `design_paths` | 受保护路径须在 `scope` 明确点名（整仓通配不算）；仅改 `REVIEW.md`、`CONSTRAINTS.md` 或显式 `policy.design_paths` 需填 `design` 拍板单 |
| `avoid` + 删测拦截 | 禁止触碰 `avoid` 文件，禁止未授权删除基线已有测试 |
| `check_committed` | 收尾前拦截未提交改动，防空提交或误关单 |
| `extra_checks` + `run_staticcheck` | 收尾自动执行本仓自定义检查点与静态检查 |
| 自动返修 + `rework_pending` | 可恢复收尾失败或编号返工项漏填 `rework_addressed` 时自动续跑原会话返修（最多 2 次）；推分支前核对云端无更新返工或取消 |

- **精简简报（预算 23 KB）**：仅注入任务包、`context_files` AST 函数签名大纲、「1 跳依赖签名」与跨模块 **`【近似既有函数清单】`**、返修/返工输入、过滤后偏好、与 `scope` 命中的踩坑全文（其余最多 5 条标题）及收尾方式；其余长文档仅给路径按需查阅。
- **会话连续性**：新任务开新会话；同任务的自动返修、返工与追问在匹配同一执行器时续接原会话（跨工具隔离）。

## 鉴权模型、结构化控制流与常驻派发线

- **鉴权与角色边界**：服务端 `devstack server` 为唯一鉴权与状态真相源。Web 面板由所有者通过飞书限时动态码（带全局发码冷却与单码试错即毁上限）换取持久会话；后台机器进程（`bridge` / `repohost` / `mcp`）凭静态 Bearer Token 按角色与工作区边界访问，写操作一步直调完成。
- **结构化控制指令（`control.*`）**：远程新建项目、改文档、合并任务与执行端热升级（`upgrade_bridge`）统一经服务端结构化 RPC（`control.send` 发起、`control.get` 查询、`control.reply` 回写结果）在派发方/面板、`devstack repohost` 与执行端 `bridge` 之间流转，不走特殊前缀聊天口令。
- **常驻派发线**：仅在配置 `DEVSTACK_DISPATCH_TOKEN` 的受控本机按角色与 Token 边界运行；程序硬拦截 `ship`、`upgrade_bridge`、`tasks(cancel)`、`command(run)`、`review(record, ship=true)` 与受保护架构派单等高危工具。

## 线程、随记、命令任务与定时记忆

- **任务线程、告警与随记**：任务线程挂在任务下，话题线程（`THR-`）用于话题沟通（运行中任务收到普通留言由只读会话回答，仅 `interrupt=true` 打断续跑）；系统与规则告警走 `channel.post`；长期交接、灵感与备忘统一写入账号级随记 `note.*`。
- **命令任务（`review="cmd"`，`command(action="run")`）**：不起模型、不建任务工作树，在白名单与超时保护下执行 `verify` 命令，输出（≤1MB）由 `command(action="output")` 分页读取。
- **自记任务（`review="self"`，`track(action="upsert", kind="self")`）**：派发方自办工作进度记录，不推执行端 inbox、不走代码审计。
- **持续脚本任务（`review="script"`，`track(action="upsert", kind="script")`）**：用于后台长期运行的采集/回测/监控脚本，新建默认进入 `in_progress`、不推执行端 inbox、不走代码审查；`expected_minutes=0`（默认）不触发 10 分钟静默红警，显式设正整数则作为心跳超时阈值；完成后经 `track(action="done")` 或面板抽屉快捷结单并可唤醒下游 `depends_on`。
- **定时任务**：经 `devstack schedule create` 创建（须所有者显式授权），可选 `gate` 门禁命令（返回 0 静默跳过，非 0 才唤醒）。
- **记忆分工与过期过滤**：
  - `ARCHITECTURE.md`（仅记顶层分工、部署关系与核心约束决定；模块与调用链由程序实时 AST 动态派生）、`CONSTRAINTS.md`、`REVIEW.md`、`knowledge/ENVIRONMENTS.md`、`docs/adr/`；
  - `knowledge/PREFERENCES.md`（`## 给所有 AI` 进执行端，`## 只给派发方` 自动屏蔽）；
  - `knowledge/PITFALLS.md`（经 `devstack pitfall` 维护；`expires` 与偏好行末 `（到期 YYYY-MM-DD）` 过期后自动不进简报）；
  - 规则防老化通过 `devstack rules check` 写入查重/防泄漏、`memory_context`/`devstack patrol` 有债单行轻提示与 `devstack rules report` 7 天僵尸/噪音体检闭环。

## 恢复速查

| 症状 | 处理方式 |
| --- | --- |
| 任务卡在 `in_progress` 或久无进度 | 跑 `devstack patrol` / `devstack wip` 查分支与心跳，必要时 `tasks(action="amend")` |
| 合并冲突导致 `ship` 中止 | 纯执行端分支记 `changes_requested` 退回重合 `origin/main`；含派发方提交则由派发方合后重跑 `ship` |
| `devstack arch check` 报死路径/死符号 | 对照真实源码文件与符号修正 `ARCHITECTURE.md` 中的引用路径 |
| `devstack rules check .` 报错 | 按输出清理重复/重叠、密钥疑似项、死引用、孤儿技能或模板私有泄漏 |
