# PROTOCOL.md — 循环协议

状态、迁移、门禁、谁做什么。方向与不变量见 `ARCHITECTURE.md`；操作步骤见 `docs/runbooks/`。
任务以 devhub 为准；本机 `state/` 是执行依据和缓存（不进 git，只留 `state/project.json`），丢了由桥按 devhub 重新验签重建。

## 角色

| 角色 | 做什么 |
| --- | --- |
| 所有者 | 定目标、改约束、批准例外；在面板对话里确认任务包 |
| 派发方 | 建任务、定 scope 与验收、维护 `ARCHITECTURE.md`、审查、审计、合并、关闭；签名 |
| 执行端 | 在 scope 内实现、提交、用 `devctl lean done` 写 `summary.md`（给人看）和 `summary.json`（程序读）；卡住加 `--blocked`（可带 `--kind input|failed`：input = 等派发方/所有者给信息、决定、权限、改 scope；failed = 试过两种办法都不行；缺省 failed，“方案待确认”开头自动 input） |
| 整理者 | 普通任务：把关闭的任务沉淀进踩坑、架构图、规划；偏好和约束只提建议（`docs/runbooks/memory-maintenance.md`） |
| 讨论 | 只读回答，不改文件；沟通线另出任务包 |
| 桥 | 设备上每仓库两条线，一条线一个令牌身份、同一时刻一个进程：**任务线**拉任务、验签、建本地任务、程序收尾、跑命令任务、回写进度、推送审分支、跑讨论；**沟通线**只跑讨论 |
| devhub | 编号、任务、线程、审计、定时任务、面板；只存储转发、不被信任，它给的内容执行端都验签 |

## 状态机

```
backlog → ready → in_progress → review ──→ done
                     │  ↑          │
                  blocked └────────┘
```

| 迁移 | 守卫 |
| --- | --- |
| `ready → in_progress` | 依赖 done、租约空闲 |
| `in_progress → blocked` | 必须给原因；种类写进 `meta.blocked_kind`（没给按原因自动判） |
| `review → in_progress` | 返工：持有者写原因，不重新领取 |
| `in_progress/review → done` | 过「门禁」 |
| `any → cancelled` | 写原因，保留记录 |

非法迁移报错；`--force` 只用于人同意的事故恢复，关闭时必须带 `--reason`（原因、批准人、补偿措施），进度可见；`--waive-verify` 只豁免“最近一次验证没过”一项。

## 任务

- `state/tasks/<编号>-*.md`：frontmatter 是权威状态，正文是叙述；必需章节：背景、目标、验收标准、进度。
- 编号：WS 任务用 WS 号（`CLD-0027`，返工 `CLD-0027-r2`），本地任务自动 `T-xxxx`；一个任务全链路（文件、交接、提交、线程、分支）一个号。
- 验收项 `- [ ] A1 ...`，`devctl task accept <id> A1` 打勾；交接 `state/handoffs/<id>.md`（送审时全文写回云端任务的 `handoff` 字段，不在任务线程重复发）。
- 看板 `state/board.json`、`state/STATUS.md` 由 devctl 生成（`devctl status --write` 重建）；简报 `state/briefs/` 由 `devctl task brief` / `loop` 按需重写，都不手改。

## 领取、租约、并行

- `task claim` 在 `state/.lock` 内原子完成；工作区有未提交改动领取不了。租约默认 7200s；`devctl loop` 等执行者时按租约一半自动续租，手工直跑 runner 用 `task heartbeat`，过期可被接管；`task release` 回 `ready`。
- 每 agent 进行中任务建议 ≤2，超了只提示。
- 默认并行：桥给每个任务建一份桥检出（主仓库的 worktree，`state/loop/checkouts/<号>`）并并入最新 `origin/main`，再从它建执行者的独立克隆
  （`state/loop/tasks/<号>`，自己的 `.git`，CLD-0732）；范围重叠不排队，只受并发上限 `max_agents` 限制；
  简报列出改同样文件的在跑 / 未合并任务。手工并行用 `devctl worktree create`。
- `state/` 只在主工作区（`DEVCTL_ROOT`），worktree 只放代码；worktree 里验证用 `task verify --cwd <dir>`。
- 收尾前合最新 main，有冲突在本会话解决、重跑验证（`docs/runbooks/closeout-gates.md`）。

## 循环

```
桥：领取 → 克隆里 devctl loop 起执行者（精简简报）→ 执行者实现、提交、lean done → 程序收尾（桥检出里）：取回提交 → 合 main → verify → accept → handoff → done → 送审
```

代码根不是 git 仓库时桥不开工，日志写“不支持”。
桥跑 `devctl loop --workdir <克隆> --task <号> --runner "<命令>"`（执行者在克隆里跑，领取门禁在桥检出）；runner 非 0 退出则任务 blocked。
桥只把克隆当数据读（fetch 任务分支、比文件），不在克隆里跑 git（`lib/devbridge/gitops.py` 的 fetch_clone / clone_changes）。
执行端只实现、只跑相关测试，做完 `devctl lean done "<说明>" [--anomaly "…"] [--durable "…"] [--blocked "…"] [--kind input|failed]` 一条命令提交并写
`state/artifacts/<任务号>/summary.md`（给人看）和 `summary.json`（程序收尾读：说明、发现的异常、长期结论、卡住的原因和种类）；
合 main、verify、勾验收、交接（`anomalies` 进“发现的问题”、`durable` 进“长期结论”）、过下面的门禁、送审由程序收尾做（`lib/devbridge/lean.py`）。
卡住时程序收尾置 blocked，`blocked_kind` 写进 `meta.blocked_kind` 并由桥推到 devhub；派发方 `pending` 的 blocked 项带 kind（needs_input / failed），
久没动静的项是 `why: quiet`（带 minutes，只报不改状态）。
人工收尾（程序收尾修不了时）用 devctl 分步 `task verify → task accept → task handoff → task done`。
`task verify` 按顺序跑，一条失败就停，后面的记“跳过”（静态检查排第一条，不过就不跑测试）；有跳过的不做下面的基线判断，照旧退回。
verify 只挂了与本任务无关（`tests/run.py` 按本任务改动选不中、也没改到）、在合入的 main 基线上只重跑一次、同样失败的测试：不叫回执行者，交接记“main 上本来就挂：…”、上报派发方，程序收尾用 `done --waive-verify --reason`（只豁免验证一项，其余门禁照查；`lib/devbridge/basefail.py`）。

## 门禁（done）

1. 验收全勾（豁免要 `--waive-acceptance --reason`）。
2. 配了 `verify` 的，最近一次验证通过（确实只挂 main 上本来就挂的测试可加 `--waive-verify --reason`，只豁免这一项）。
3. 交接的摘要、发现的问题、验证有实际内容（看到的异常都写，没有写“无”）；“长期结论”每条是 `无` / `[待确认]` / `[已写入] <文件>`（策略 `require_durable`）。
4. 改动边界：领取基线到当前工作区的差异不越出 `scope`、不碰未授权的受保护路径（`devctl task scope <id>` 自查）；分支已含 `origin/<默认分支>` 时只算本任务自己的改动。
5. 分支已合进最新 `origin/<默认分支>`、改动文件没有冲突标记；没改文件的任务不查，拉取失败只警告。

不满足就报错并给修复命令。派发方 `track_done` / `close_task` 另有收尾四项（可省略，见 `docs/runbooks/closeout-gates.md`）。
云端已完成（devhub 上的 done）是最终决定：桥的对账 / 关闭事件用 `devctl task done --sync --reason` 把本机副本直接同步成 done，
不跑上面 1–5，只记 journal 足迹（本机 state 是缓存，C-001）。

## 护栏（策略，`devctl policy` 查改）

| 策略 | 作用 |
| --- | --- |
| `require_scope` | 无 scope 不能领取 |
| `protected_paths` | 规则、框架、方向文档；scope 明确写出才能改（整仓通配不算） |
| `auto_scope` | 测试与文档目录自动在 scope 内 |
| `require_durable` | 交接必须写长期结论 |
| `auto_archive` / `archive_after_days` | done 后归档旧任务与事件 |
| `consolidate_every` / `consolidate_chars` | 记忆整理时机 |
| `version_memory` | 归档、整理、回滚提交成 `memory:` 版本 |

简报只有精简版（`lib/devctl/lean.py`）：任务包、scope 与代码位置、偏好、相关踩坑、安全红线、做完怎么交；约束、架构、协议只给路径。
新任务开新会话；同一件事的后续（返工、答复后继续）接原会话。进度、交接、踩坑经 devctl 写，不算越界。

## 签名与信任名单

- **签名的**（让执行端做新事或进简报）：任务定义（一律 `v2`，含指派对象，改派即失效；`v1` 只保留验签读端，旧任务 30 天内照常有效）、能叫醒的留言、`changes_requested` 审计意见、
  定时任务（`s1`）、通用偏好（`p1`）、设备登记 / 删除指令、面板的【合并任务】（所有者设备签名，建仓库端验签后由 GitHub 用 merge commit 合）。**不签**：取消、通过、优先级、定时任务暂停 / 恢复 / 取消、`track`——只会让执行端少做事。
- **协议版本**：任务签名带整数 `proto`（`devsig.PROTOCOL`，没有的旧任务按 0）；桥比任务旧时不验签、不拒绝，先自更新到要求版本再照常验签。**加签名字段要加 `PROTOCOL`**，字段含义变了也一样（例：`refs.retest_kit`），不只是增删字段；忘了会被 `test_devsig` 的版本→字段表拦下。当前 5：带 `cmd_timeout` 的命令任务签 5（见 `docs/runbooks/dispatch-for-executors.md`“命令任务”）；任务带 `agent`（dsh / claude / codex，签名 refs `kind=agent`）签 4，只带 `model` 的仍签 3，都不带的签 2。
- **由谁做**：`dispatch_task` / `amend_task` 的 `assignee` 选执行端（如 `dev-1`）或派发方自己（如 `cloud-1`：照常 PR、全量测试、审计，不是 `track` 自记任务）。
  改派签 `v2`（`v1` 任务随之升级）；桥验签通过才停执行者、取消本地副本，没签名或伪造的照常做；改派回来重新验签拉取。
- **信任名单** `~/.config/devloop/trusted/`：每个签名者 `<名字>.pub.pem` + 可选 `<名字>.json` 范围。名单为空 = 任务和指令一律不执行（CLD-1215）；留言只记录不叫醒（任务线程只记本机日志）、远程登记拒绝。
- **范围**（缺 = 不限，空列表 = 全不允许）：`workspaces`（`*`、`/acme/*` 或相等；限了工作区的签不了通用偏好）；
  `assignees`（任务只认签给这些执行端的 `v2`；定时任务、设备指令看目标执行端）；`allow`（`task` `message` `audit` `schedule` `prefs` `device`）；
  `lines`（`task` / `talk`）。字段写错整项不认。
- **验签失败**：任务不建、记为已拒绝并告诉派发方；留言照记、不叫醒，标“·未签名”或“·设备未登记”；返工意见只记进度；`[结束]` 不生效。新拉的任务还必须指派给本执行端或未指派。
- **防重放**：签名绑定工作区（`p1` 除外）；普通签名 30 天有效；换到别的任务 / 消息上拒绝；留言、返工意见、设备指令一个签名只用一次；
  【合并任务】的签名 15 分钟内有效（一次性动作，不用 30 天），同一条消息重投只补回执；
  `s1` 按定时任务记账、不过期，`p1` 按版本号防回滚。账本在 `~/.local/state/devloop/`，执行端写不了。
- **网页设备（`web-<名>`）**：范围固定 `allow=message`、`lines=talk`；签的留言只在讨论里叫醒（沟通线、任务线的话题线程），且讨论命令必须只读；
  `perm=task` 的设备在任务线还可签一种审计：`changes_requested`（面板「退回修改」；`approved` / `blocked` 照旧不认）；签不了任务、定时任务、偏好、设备指令。
  登记：本机 `hub trust device`，或派发方 MCP `remote_config`（`action=trust_device`）签 `device` 指令、由任务线从 devhub 取公钥重算哈希后写入。面板“已信任”只是展示，不作授权依据。
  细节见框架仓库的[设备桥 runbook](https://github.com/0xlinwen/devloop/blob/main/devloop/docs/runbooks/device-bridge.md)。

## 讨论

- **任务线程**挂在任务上，**话题线程**（`THR-`）不挂。叫醒看消息的 `wake`，还要验签通过（名单为空时一律不叫醒）；自动回复不叫醒。
- **任务线**：本地进行中的任务收到叫醒默认不打断执行者：记一条进度，由执行端身份的只读讨论在任务线程回答；留言签了 `interrupt`（勾“让执行者照这个改”）才停当前会话、带留言续跑。卡住的任务照旧恢复；其它状态的任务或话题 → 开讨论会话；本地没有的任务 → 自动回复请对方派任务。
- **沟通线**：只讨论，不接着、不新建任务。例外：沟通线回复末尾附 `任务包`，所有者（设备签名、权限 task）确认后沟通线写 `【安排】`，桥按任务包建设备任务派给同机任务线；任务线重新验签并核对内容与任务包一字不差。
- 讨论会话只读（`DEVTASK_MODE=discuss`，MCP 只给只读工具），在讨论副本里跑、每轮还原，主工作区不碰；一个线程一个会话；记录只经 `devctl discuss` 写。
- 要改东西就派任务；结论由派发方转成任务、ADR 或长期结论。签过名的 `[结束] 结论` 关闭话题，再被叫醒自动重开。

## 计划关口、审查、关闭

- `plan_first`：执行端第一步不改文件，用 `devctl lean done "<说明>" --blocked "方案待确认：<做法、改哪些文件、风险和替代方案>"` 交方案，随后由程序收尾置 blocked；派发方在任务线程答复叫醒后接着做。`pending` 标 `plan_review`。
- `auto_close`（免审）：做完没改代码直接关闭；改了照常送审。
- `command`（命令任务，`review: "cmd"`，签进签名；一律签 v2、必须写 assignee，桥只执行签给自己的，执行记录在家目录、只跑一次）：不带 plan，命令写在 verify；每条命令的超时走 refs.kind=cmd_timeout（1–3600 秒，由 `task_fields` 签进 `cmd_timeout` 字段；带它的任务协议 5，不带的任务签名字节不变）；桥验签后不建 worktree、不起执行者，在仓库主目录逐条执行（白名单 + macOS 沙箱，见 `lib/devbridge/cmdtask.py`），全部退出码 0 置 done，有一条非 0、不在白名单，或没给 cmd_timeout 的任务 300 秒没有新输出置 blocked（给了 cmd_timeout 的只按它停）；每条完整输出（≤1MB）在置状态前用 `task.output.put` 传上 devhub（`command_output` 取）；设备任务不能是命令任务。
- `run_review`：给送审任务（分支 `dev/<任务号小写>` + 提交号）派签名、免审、只读的审查任务给原执行者新会话；必查文档一致、该记的踩坑、新规矩是否入约束 / 偏好；结论只作参考。
- 关闭送审任务要有 `approved` 审计；合并、关闭由派发方 / 所有者决定。收尾四项与结束钩子见 `docs/runbooks/closeout-gates.md`。
- 合并走 `ship`（`devctl ship` / MCP `ship`）：合并前试合、全量、独立审计、推 `merge/<id>`；合并后派 devhub 部署（在关任务前）、关任务、发 kit（`docs/runbooks/dispatch-for-executors.md`）。

## 定时任务

- 派发方 `hub schedule create`（或 MCP `schedule_create`）：`every`（≥60 秒）或 `cron`+`tz`，加指派对象、任务模板、可选 `gate`、`until`，整体签 `s1`；模板不能改，要改就取消重建。
- devhub 每次运行按模板生成普通任务；上一次没结束就跳过、不补跑；执行端按签名的触发方式限速。
- 有 `gate` 先在仓库主目录跑（≤120 秒）：退出 0 直接置 done、不叫 agent。没改代码直接 done；改了照常送审。操作见框架仓库的[设备桥 runbook](https://github.com/0xlinwen/devloop/blob/main/devloop/docs/runbooks/device-bridge.md)。

## 记忆

- **分工**：`ARCHITECTURE.md` 方向与不变量；`CONSTRAINTS.md` 红线；`knowledge/PREFERENCES.md` 习惯与纠正（`## 给所有 AI` 进执行端与讨论简报，`## 只给派发方` 不进）；
  `knowledge/PITFALLS.md` 踩坑（改写 `pitfall update`、过时 `pitfall retire`）；`knowledge/ENVIRONMENTS.md` 构建 / 测试 / 启动；`docs/adr/` 有取舍的决策；
  `architecture.json` 模块与场景（按 `skills/architecture` 写，`devctl arch check` 校验，桥推给面板）；它和 `plans/` 是项目文档，不进记忆版本。
  跨项目通用偏好由派发方签名存在 devhub，桥验签后缓存。`state/` 是过程记录，不是长期记忆。
- **送达**：会话开始和压缩后只给目录地图（`hub memory-context --hook`），细节按需读；执行端 / 讨论的首条提示就是简报，压缩后只提示重读简报。简报知识段受 `brief_knowledge_budget` 限制，装不下给索引。
- **过期**：踩坑 `--expires`、偏好行末“（到期 YYYY-MM-DD）”；过期条目不进简报。
- **整理**：`devctl memory due` 判断时机（按数量触发的定时任务 `gate`），到了才把「整理者 #n」任务交给执行者（材料由桥从 devhub 取，模板见 `docs/runbooks/memory-maintenance.md`）；`[待确认]` 由派发方定。
- **写入检查**：像密钥的内容直接拒绝（记忆写入、`task handoff`，以及 `task done` 对已落盘的交接文件）。版本与回滚见 `docs/runbooks/memory-maintenance.md`。

## 恢复

| 症状 | 处理 |
| --- | --- |
| 领取者失联 / 卡在 in_progress | `devctl loop` 起的执行者由 loop 自动续租；loop 已停或手工直跑用 `task heartbeat`，否则等租约过期 `claim` 接管 |
| 误关任务 | `task status <id> --status review --force --reason ...` |
| 代码已合并、主干前进，边界把别人的改动算进来 | 派发方 `devctl task scope <id> --until <本任务最后的提交>` |
| 看板不一致 | `devctl status --write`；以任务文件为准 |
| `devctl check` 报错 | 按提示修；记账类问题（缺章节、blocked 无原因、依赖未完成）只算警告 |
