# PROTOCOL.md — DevStack 协作协议

状态、迁移、门禁与角色分工。方向与不变量见 `ARCHITECTURE.md`；操作细则见 `rules-kit/docs/runbooks/`；命令速查见 `rules-kit/base/commands.md`。
任务与协作状态以云端 `devstack server` 为唯一真相（C-001）；本地执行端不维护独立状态库，仅在隔离克隆中读写 `.devstack-brief.md` 与 `.devstack-summary.json`。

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
| `in_progress/review → done` | 通过收尾门禁与 `approved` 审计（或符合免审条件 `auto_close` / `command`） |
| `any → cancelled` | 必须写取消原因；若存在未结束任务依赖它，服务端与派发方双重拦截 |

非法迁移直接拒绝；事故恢复强制关闭（`--force`）或门禁豁免（`--waive-acceptance`、`--waive-verify`）必须附带结构化 `--reason`（原因、批准人、补偿措施）并写入任务进度与交接留痕；`--waive-verify` 仅豁免“最近一次验证失败”一项，其余门禁照常执行。

## 领取、worktree 并行与隔离克隆

- **双层隔离（`worktree` + 隔离克隆）**：`devstack bridge` 领单后先在主仓建任务专属 `git worktree`（`<stateDir>/checkouts/<任务号>`，分支 `dev/<任务号>`，基线对齐最新 `origin/main`），再从该 `worktree` 用 `git clone --no-hardlinks` 派生独立克隆（`<stateDir>/tasks/<任务号>`，拥有独立 `.git`）写入 `.devstack-brief.md` 并拉起执行器。默认并发上限 `max-agents=10`，主工作区全程不被触碰。
- **安全边界（只把克隆当数据读）**：执行器仅在隔离克隆内运行，无法触碰主仓或 `worktree` 的 `.git` 元数据与钩子；收尾时桥在 `worktree`（`checkouts/<任务号>`）内通过任务私有临时 ref 从克隆 `fetch` 取回提交，不在克隆目录里执行收尾合并或推送操作。
- **并行与冲突**：范围重叠的任务照常并行派入 `ready`（只受 `max-agents` 限制）；收尾前由桥在 `worktree` 内合入最新 `origin/main` 并更新 `BaseSHA`，若发生合并冲突则退回执行端解决并重跑验证。独立审查与 `devstack ship --batch` 叠合验证同样在独立临时 `git worktree` 中完成。
- **执行端交付**：执行者只改 `scope` 内文件、跑相关测试并提交，把改动说明、异常（`anomalies`）、长期结论建议（`durable`）或阻塞原因（`blocked`）写入 `.devstack-summary.json`。

## 循环与程序收尾

```text
派发方签发任务 → devstack bridge 验签领取
  → 主仓建任务 worktree（<stateDir>/checkouts/<任务号>，分支 dev/<任务号>）
  → 从该 worktree 派生独立隔离克隆（<stateDir>/tasks/<任务号>）并写 .devstack-brief.md
  → 执行器在隔离克隆内实现、提交并写 .devstack-summary.json
  → 桥在 worktree 内只读 fetch 取回提交 → 合最新 origin/main → 校验 scope/受保护路径/删测 → 跑 verify 与 .devstack.json extra_checks → 推 dev/<任务号> → 置 review
  → 派发方在独立 worktree 审查 + review(action="record", verdict="approved", head_sha) → devstack ship（临时 worktree 叠合验证）/ repohost 合并关单
```

- 桥在执行器运行期间实时解析 NDJSON 遥测，按阶段上报开工分段（拉到 / 排队 / 代码就绪 / 已启动）、当前步骤与 `[用时]`。
- `verify` 按顺序执行，第一条失败即停；验证或 `extra_checks` 未过、`scope` 越界、或未授权删除已有测试时，桥拒绝送审并置 `blocked` 或退回。
- **`basefail`（主干基线既有失败）处理**：若 `verify` 仅失败于与本任务改动无关、未触及且在最新 `origin/main` 基线重跑一次同样失败的既有测试，不退回执行者；在交接中注明 `main 基线既有失败：<测试与输出>` 并上报派发方，仅通过 `--waive-verify` + `--reason`（写明原因、批准人、补偿措施）豁免验证这一项，其余门禁照常校验。
- 对只读/调研/部署类任务设 `auto_close: true`：若未改动仓库代码，通过验证后直接关闭；若改动了代码，仍强制送审。

## 门禁、护栏与精简简报（`.kit.json` + `.devstack.json`）

DevStack 采用「一套全量程序 + 两层配置开关」隔离不同项目：
1. **套件层（`rules-kit/.kit.json`）**：声明 `code_branch_review`、`require_verify`、`allow_quiet_close`、`review_file` 等通用门禁开关。
2. **项目层（项目根 `.devstack.json`）**：声明本仓专属 `protected_paths`、`design_paths`、`large_code_files`、`run_staticcheck`、`policy.extra_checks` 等策略，由 MCP 派单前与桥收尾前自动读取执行。

| 护栏 / 策略 | 作用 |
| --- | --- |
| `scope` + `auto_scope` | 测试与文档目录自动放行，其余改动不得越出 `scope` |
| `protected_paths` / `design_paths` | 规则、架构与关键路径须在 `scope` 中明确点名（整仓通配不算） |
| `avoid` + 删测拦截 | 禁止触碰 `avoid` 文件，禁止在未明确授权的测试文件中删除既有测试用例 |
| `check_committed` | 收尾前检查隔离克隆无未提交改动，防止执行者忘 `git commit` 导致空提交或误关单 |
| `extra_checks` + `run_staticcheck` | 收尾时按 `.devstack.json` 自动执行本仓自定义检查点与静态检查 |
| 自动返修 + `rework_pending` | 可恢复的收尾失败（未提交/合 main 冲突/越界/verify 失败）自动带错误摘要续跑原会话返修（默认最多 2 次），超限才置 `blocked`；推分支送审前核对云端未出现更新的返工审计或取消 |

- **精简简报（预算 23 KB）**：`devstack bridge` 仅注入任务包、上轮返修提示、派发方最新签名留言与返工意见、按执行器/任务类型区分的批量合并轮次提示、过滤后的偏好、与 `scope` 命中的相关踩坑全文（其余只给最多 5 条标题索引）、架构命中提醒与收尾方式；约束全文、ADR、完整架构与协议仅给路径按需查阅。
- **会话连续性**：新任务开新会话；同任务的自动返修、返工与追问在匹配同一执行器工具时续接原会话（跨工具严格隔离不混用 `--resume`）。

收尾必检项：
1. 隔离克隆无未提交改动（`check_committed`）；
2. `verify` 与 `.devstack.json` 中匹配的 `extra_checks` 全部通过（仅在确认 `basefail` 主干基线既有失败时，经 `--waive-verify` + `--reason` 豁免验证这一项；验收豁免须经 `--waive-acceptance` + `--reason`）；
3. 改动路径不越出 `scope`、不碰 `avoid`、未授权不删既有测试；
4. 分支已通过串行去重 `git fetch` 合入最新 `origin/<默认分支>` 且无冲突标记；
5. 交接与记忆内容不得包含密钥/令牌（自动扫描拦截），且推分支前云端未到达更新的返工审计。

## 签名与信任名单

- **需签名动作**：任务定义（`v2`，绑定 `assignee` 与 `proto` 版本）、唤醒留言、`changes_requested` 审计意见、定时任务（`s1`）、全局偏好（`p1`）、设备信任指令、面板与远程 `【合并任务】`/`【改文档】`/`【新建项目】`。
- **信任名单**：默认存放于 `~/.config/devstack/trusted/`（每个签名者 `<名字>.pub.pem` + 可选 `<名字>.json` 权限范围：`workspaces`、`assignees`、`allow`、`lines`）。名单为空时拒绝执行任何任务与敏感指令。
- **防重放**：签名绑定工作区与有效期（普通指令 30 天、`【合并任务】` 15 分钟，`s1` 按定时任务去重，`p1` 按版本号单调递增），防重放账本落在受保护状态目录，执行者沙箱不可写。
- **网页设备（`web-<名>`）**：通过面板「设置 → 本浏览器」一键生成 RSA-2048 公钥上传并发起登记；经 Lark 确认或本机 `devstack trust device` / 远程 `remote_config` 写入信任名单后生效（`perm=chat` 仅聊天，`perm=task` 可在面板退回修改或发运维指令）。

## 讨论与命令任务

- **任务线程与话题线程**：任务线程挂在任务下，话题线程（`THR-`）用于讨论；运行中的任务收到普通唤醒留言时默认由只读讨论回答、不打断执行者，仅带 `interrupt=true` 时才中断并带新要求续跑。
- **命令任务（`command(action="run")`）**：不拉起模型、不建克隆，在白名单与超时保护下逐条执行 `verify` 命令，完整输出（≤1MB）通过 `task.output.put` 上传并由 MCP `command(action="output")` 分页读取，全部退出码 0 自动关闭，任一失败置 `blocked`。
- **计划关口（`plan_first`）**：执行端先不改代码，在 `.devstack-summary.json` 写明 `blocked: "方案待确认：..."` 提交方案，派发方在任务线程确认唤醒后再开工。

## 定时任务与记忆

- **定时任务**：通过 `devstack schedule create` 或 MCP `schedule(action="create")` 创建（支持 `every` 或 5 段 `cron`+`tz`，整体 `s1` 签名），可选配 `gate`（如 `devstack memory due`、`devstack pitfall due repo`、`devstack health due`、`devstack arch due`）：`gate` 返回退出码 0 时跳过本轮静默关闭，非 0 才唤醒执行器。
- **记忆分工**：
  - `ARCHITECTURE.md`（方向与目录地图）、`CONSTRAINTS.md`（私有红线）、`REVIEW.md`（主分支审查红线）、`knowledge/ENVIRONMENTS.md`（依赖与静态检查）、`docs/adr/`（有取舍的决策）；
  - `knowledge/PREFERENCES.md`（习惯与纠正：`## 给所有 AI` 进执行端与讨论简报，`## 只给派发方` 自动屏蔽不进执行端）；
  - `knowledge/PITFALLS.md`（踩坑库，经 `devstack pitfall` 增改退役；按 `scope` 命中注入全文，其余给标题索引）；
  - `architecture.json` 与 `plans/`（模块场景与规划，由 `devstack arch check` 校验并由桥同步至面板）；
  - 跨项目通用偏好由派发方 `p1` 签名存于云端 `devstack server`，桥拉取后与本项目偏好一并按需送达。
- **送达与过期过滤**：派发方/远程会话通过 `memory_context` 获取目录地图与按需摘要，执行端以精简简报（23 KB 预算）为首条输入；踩坑 `expires: YYYY-MM-DD` 与偏好行末 `（到期 YYYY-MM-DD）` 过期后自动不进简报。
- **整理与写入防泄漏**：`devstack memory due` 判断整理时机并驱动「整理者」定时任务（模板见 `rules-kit/docs/runbooks/memory-maintenance.md`）；`[待确认]` 条目交派发方/所有者定夺；所有记忆与交接写入均触发密钥防泄漏扫描拦截。服务端无快照时可从实时只读镜像回退展示。

## 恢复速查

| 症状 | 处理方式 |
| --- | --- |
| 任务卡在 `in_progress` 或久无进度 | 运行 `devstack patrol` / `devstack wip` 查分支与心跳，必要时通过 `task_manage(action="amend")` 重开或改派 |
| 合并冲突导致 `ship` 中止 | 分支仅有执行端提交时记 `changes_requested` 退回重合 `origin/main`；含派发方提交时由派发方合入主干后重跑 `devstack ship` |
| `devstack arch check` 报死路径 | 对照真实文件结构更新 `architecture.json` 与 `ARCHITECTURE.md` |
| `devstack rules check .` 报错 | 按输出补齐必填文件、清理重复编号或移除疑似密钥内容 |
