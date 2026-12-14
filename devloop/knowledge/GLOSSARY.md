# 术语

| 术语 | 含义 |
| --- | --- |
| 任务 | 可验收的工作单元，`state/tasks/<编号>-*.md`（WS 任务 `CLD-xxxx`，本地任务 `T-xxxx`） |
| 简报 | 给执行端的上下文包（`task brief`） |
| 交接 | 关闭前的结论：摘要、发现的问题、验证、长期结论必填，其余有就写 |
| 租约 | 领取后的独占期，过期可接管 |
| 门禁 | `done` 的硬检查：验收、验证、交接、改动边界、已合最新 main |
| 循环 | status → claim → 实现 → `devctl lean done`（程序收尾：合 main、verify、交接、送审） |
| 任务线 / 沟通线 | 设备桥每仓库的两条线：任务线拉任务并执行，沟通线只讨论 |
| 任务包 | 沟通线在对话里给出的任务内容（JSON），所有者确认后才建任务 |
| 标签 | 任务的分类标签（`--module`），不要求目录 |
| 踩坑 | 可复现的问题 + 根因 + 处理 + 防再犯 |
| 约束 | 跨任务红线（`CONSTRAINTS.md`） |
| ADR | 有取舍的决策记录 |
| 豁免 | 显式跳过门禁并留痕 |

## 编号前缀

| 前缀 | 是什么 | 在哪定义 |
| --- | --- | --- |
| `C-` | 约束编号，三位数从 `C-001` 起 | `devloop/CONSTRAINTS.md` 的 `## C-xxx` 条目；清单在 `devloop/lib/devrules/catalog.py` 的 `RULES` |
| `D-` | 派发方规则编号 | `AGENTS.md`「派发方规则」；清单同上 |
| `S-` | 安全边界编号 | `AGENTS.md`「安全边界」；清单同上 |
| `G-` | 程序检查点编号（由工具的拦截点引出，没有单独的规则原文） | `devloop/lib/devrules/catalog.py` 的 `RULES`，归类在 `GROUPS` |
| `PF-` | 偏好规则编号，短名写法，如 `PF-split` | 编号在 `devloop/lib/devrules/catalog.py` 的 `RULES`；规则原文在 `devloop/knowledge/PREFERENCES.md`（原文里不写编号） |
| `P-` | 踩坑编号，三位数从 `P-001` 起（偏好规则已改用 `PF-<短名>`，见上一行） | `devloop/knowledge/PITFALLS.md` |
| `ADR-` | 有取舍的决策记录 | `devloop/docs/adr/ADR-xxxx-*.md` |
| `CLD-` | WS 任务号（外部编号，返工加 `-r2`） | `devloop/lib/devctl/core.py` 的 `TASK_ID_PATTERN`；任务在 devhub |
| `T-` | 本地自动编号任务（`T-0001` 起） | 同上；发号在 `core.next_task_id` |
| `THR-` | 讨论线程号 | `devloop/lib/devctl/discuss.py` 的 `THREAD_RE` |
| `DSC-` | 讨论归档编号 | devhub 的讨论记录；本仓库主要在 `devloop/lib/devmcp/discussion.py` 读它 |
| `N-` | 随记编号，账号级从 `N-0001` 起 | devhub 的 `notes.db`；约定记在 `devloop/plans/随记.md` |

## 标签与等级

| 词 | 取值 | 在哪定义 |
| --- | --- | --- |
| `kinds` | 踩坑适用于哪类任务：`code` / `ui` / `doc` / `curator` / `ops` / `talk` / `dispatch`（talk 与 dispatch 都表示不给执行端；偏好“（适用：…）”用同一份） | `devloop/lib/devctl/memcheck.py` 的 `MEMORY_KINDS` |
| `where` | 踩坑在哪儿核对：`repo` / `mac` / `server` / `devhub`，缺省 `repo` | `devloop/lib/devctl/render.py` 的 `PITFALL_WHERE` |
| `severity` | 约束等级：`hard` / `soft` / `info`，缺省 `hard` | `devloop/lib/devctl/cli.py` 的 `--severity`；`devloop/lib/devctl/check.py` 校验 |
| `review_level` | 审查等级：`low` / `medium` / `high`（也认低 / 中 / 高），缺省 `medium` | `devloop/lib/devsig/__init__.py` 的 `REVIEW_LEVELS`；任务 refs 里 `kind=review_level` |
| `size` | 任务大小：`small` / `large`；按 scope 动到的模块数、代码文件数自动只升不降 | `devloop/lib/devmcp/tools.py` 的 `SIZE`；阈值在 `devloop/lib/devctl/core.py` 的 `DEFAULT_POLICY`（`large_modules` / `large_code_files`） |
| `priority` | 任务优先级：`P0` / `P1` / `P2` / `P3`，缺省 `P2` | `devloop/lib/devctl/core.py` 的 `PRIORITIES` |

## 一词多义

- `review` 三义：
  - 状态 `review`：任务已交独立审查（`devloop/lib/devctl/core.py` 的 `STATUSES` / `TRANSITIONS`）。
  - 字段 `review_level`：任务 refs 里的一项（`devloop/lib/devsig/__init__.py` 的 `REVIEW_LEVEL_KIND`），签进签名。
  - 等级：`low` / `medium` / `high` 三个值（`REVIEW_LEVELS`），不是状态。
- 状态两套名字：自记任务（track）用 `todo` / `doing`，devctl 任务用 `ready` / `in_progress`；对应关系固定在 `devloop/lib/devmcp/tools.py` 的 `TRACK_STATUS`（其余 `review` / `blocked` / `done` / `cancelled` 同名）。
