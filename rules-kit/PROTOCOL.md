# PROTOCOL.md — DevStack 协作协议

状态、迁移、门禁与角色分工。方向与不变量见 `ARCHITECTURE.md`；操作细则见 `rules-kit/docs/runbooks/`；命令速查见 `rules-kit/base/commands.md`。
任务与协作状态以云端 `devstack server` 为唯一真相（`B-002`）；本地执行端不维护独立状态库，仅在隔离克隆中读写 `.devstack-brief.md` 与 `.devstack-summary.json`。

## 角色

| 角色 | 做什么 |
| --- | --- |
| 所有者 | 定目标、改约束与红线、批准高风险决策；在面板对话中确认任务与合并 |
| 派发方（`devstack mcp`） | 查记忆与源码、写规划、拆派签名任务、监督进度、组织独立审查与 `ship` 合并 |
| 本地设备桥（`devstack bridge`） | 监听云端事件、RSA-2048 验签、建隔离克隆、拉起执行器、跑收尾门禁、回写进度与分支、上报本机目录/知识/架构/模型 |
| 镜像与合并端（`devstack repohost`） | 定时同步业务仓库与 `devstack-kits` 镜像，验签执行 `【新建项目】`、`【改文档】`、`【合并任务】` |
| 云端任务中枢（`devstack server`） | 存储转发任务、线程、审计、定时计划、随记、讨论与面板数据；本身不持有私钥、不被信任，指令由执行端独立验签 |

## 状态机

```text
backlog → ready → in_progress → review ──→ done
                     │  ↑          │
                  blocked └────────┘
```

| 迁移 | 守卫 |
| --- | --- |
| `ready → in_progress` | `depends_on` 全部 `done`、执行端验签通过、租约空闲 |
| `in_progress → blocked` | 必须写明阻塞原因与种类（`input` 等信息/拍板/改 scope；`failed` 两种方案均失败） |
| `review → in_progress` | 返工：写入 `changes_requested` 审计意见（标原因标签），执行端续跑 |
| `in_progress/review → done` | 通过收尾门禁与 `approved` 审计（或符合免审类型 `auto` / `self` / `cmd` / `script`） |
| `any → cancelled` | 必须写取消原因；存在未结束任务依赖它时由服务端与派发方双重拦截 |

非法迁移直接拒绝；确需豁免审计合并（`devstack ship --skip-audit --reason "<结构化原因>"`）或处理主干基线既有失败（`basefail`）时，必须附结构化原因并写入 `rule.emit("C-007")` 留痕，其余门禁照常执行。

## 领取、worktree 并行与隔离克隆

- **双层隔离（`worktree` + 隔离克隆）**：`devstack bridge` 领单后在主仓建任务专属 `git worktree`（`<stateDir>/checkouts/<任务号>`，分支 `dev/<任务号>`，基线对齐最新 `origin/main`），再以 `git clone --no-hardlinks` 派生独立克隆（`<stateDir>/tasks/<任务号>`）写入 `.devstack-brief.md` 拉起执行器。默认并发上限 `max-agents=10`，主工作区全程不被触碰。
- **安全边界（只把克隆当数据读）**：执行器仅在隔离克隆内运行；收尾时桥在 `worktree` 内通过私有临时 ref 只读 `fetch` 取回提交，不在克隆目录里合并或推送。
- **并行与冲突**：互不依赖任务并行派入 `ready`；若 `scope` 与在途任务重叠，派单门禁会记录 `G-scope-overlap` 提醒冲突风险但不阻塞派发，收尾前由桥合入最新 `origin/main` 并刷新 `BaseSHA`，有冲突则退回执行端解决并重跑验证。
- **执行端交付**：只改 `scope` 内文件、跑相关测试并提交，把改动说明、`anomalies`、`durable`、`rework_addressed`（编号返工逐条对账）或 `blocked` 写入 `.devstack-summary.json`。

## 循环与程序收尾

```text
派发方签发任务 → devstack bridge 验签领取
  → 建任务 worktree → 派生独立隔离克隆 + .devstack-brief.md
  → 执行器在隔离克隆内实现、提交并写 .devstack-summary.json
  → 桥在 worktree 只读 fetch 取回提交 → 合最新 origin/main → 校验 scope/受保护路径/删测/地图/引用 → 跑 verify 与 extra_checks → 推 dev/<任务号> → 置 review
  → 派发方在独立 worktree 审查 + review(action="record", verdict="approved", head_sha) → ship 叠合验证合并关单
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
| `protected_paths` / `design_paths` | 规则、架构与关键路径须在 `scope` 明确点名（整仓通配不算） |
| `avoid` + 删测拦截 | 禁止触碰 `avoid` 文件，禁止未授权删除基线已有测试 |
| `check_committed` | 收尾前拦截未提交改动，防空提交或误关单 |
| `extra_checks` + `run_staticcheck` | 收尾自动执行本仓自定义检查点与静态检查 |
| 自动返修 + `rework_pending` | 可恢复收尾失败或编号返工项漏填 `rework_addressed` 时自动续跑原会话返修（最多 2 次）；推分支前核对云端无更新返工或取消 |

- **精简简报（预算 23 KB）**：仅注入任务包、返修/返工输入、过滤后偏好、与 `scope` 命中的踩坑全文（其余最多 5 条标题）、架构命中提醒与收尾方式；其余长文档仅给路径按需查阅。
- **会话连续性**：新任务开新会话；同任务的自动返修、返工与追问在匹配同一执行器时续接原会话（跨工具隔离）。

## 签名、信任名单与常驻派发线

- **需签名动作**：任务定义（`v2`）、唤醒留言、`changes_requested` 审计、定时任务（`s1`）、全局偏好（`p1`）、设备信任指令及远程 `【合并任务】`/`【改文档】`/`【新建项目】`。
- **信任名单**：存放于 `~/.config/devstack/trusted/`（`<名字>.pub.pem` + 可选权限配置）；名单为空拒绝任何敏感指令。防重放账本落在执行者沙箱不可写目录（普通指令 30 天、`【合并任务】` 15 分钟）。
- **网页设备（`web-<名>`）**：面板「设置 → 本浏览器」生成 RSA-2048 公钥上传并发起登记，经确认写入信任名单生效（`perm=chat` 仅聊天，`perm=task` 可退回修改或发运维指令）。
- **常驻派发线**：仅在配置 `DEVSTACK_DISPATCH_TOKEN` 的本机运行；只认信任名单内 `perm=task` 验签消息，程序硬拦截 `ship`、`tasks(cancel)`、`command(run)`、`upgrade_bridge`、`review(record, ship=true)` 与受保护架构派单。

## 讨论、命令任务与定时记忆

- **任务线程与话题线程**：任务线程挂在任务下，话题线程（`THR-`）用于讨论；运行中任务收到普通留言由只读讨论回答，仅 `interrupt=true` 打断续跑。
- **命令任务（`review="cmd"`，`command(action="run")`）**：不起模型、不建克隆，在白名单与超时保护下执行 `verify` 命令，输出（≤1MB）由 `command(action="output")` 分页读取。
- **自记任务（`review="self"`，`track(action="upsert", kind="self")`）**：派发方自办工作进度记录，不推执行端 inbox、不走代码审计。
- **持续脚本任务（`review="script"`，`track(action="upsert", kind="script")`）**：用于后台长期运行的采集/回测/监控脚本，新建默认进入 `in_progress`、不推执行端 inbox、不走代码审查；`expected_minutes=0`（默认）不触发 10 分钟静默红警，显式设正整数则作为心跳超时阈值；完成后经 `track(action="done")` 或面板抽屉快捷结单并可唤醒下游 `depends_on`。
- **定时任务**：经 `devstack schedule create` `s1` 签名创建，可选 `gate` 门禁命令（返回 0 静默跳过，非 0 才唤醒）。
- **记忆分工与过期过滤**：
  - `ARCHITECTURE.md` + `architecture.json`、`CONSTRAINTS.md`、`REVIEW.md`、`knowledge/ENVIRONMENTS.md`、`docs/adr/`；
  - `knowledge/PREFERENCES.md`（`## 给所有 AI` 进执行端，`## 只给派发方` 自动屏蔽）；
  - `knowledge/PITFALLS.md`（经 `devstack pitfall` 维护；`expires` 与偏好行末 `（到期 YYYY-MM-DD）` 过期后自动不进简报）；
  - 规则防老化通过 `devstack rules check` 写入查重/防泄漏、`memory_context`/`devstack patrol` 有债单行轻提示与 `devstack rules report` 7 天僵尸/噪音体检闭环。

## 恢复速查

| 症状 | 处理方式 |
| --- | --- |
| 任务卡在 `in_progress` 或久无进度 | 跑 `devstack patrol` / `devstack wip` 查分支与心跳，必要时 `tasks(action="amend")` |
| 合并冲突导致 `ship` 中止 | 纯执行端分支记 `changes_requested` 退回重合 `origin/main`；含派发方提交则由派发方合后重跑 `ship` |
| `devstack arch check` 报死路径/死符号 | 对照真实文件与符号更新 `architecture.json` 与 `ARCHITECTURE.md` |
| `devstack rules check .` 报错 | 按输出清理重复/重叠、密钥疑似项、死引用或模板私有泄漏 |
