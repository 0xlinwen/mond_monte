# skills — 核心操作技能与专项手册索引

仓库内高频核心技能，按触发场景按需读取。随模板同步到 `rules-kit/skills/<名字>/SKILL.md`（项目私有技能放 `skills/<名字>/SKILL.md`）；每份技能与专项操作单均与入口规则显式绑定，严禁新增无入口引用的孤儿文档。

- **frontmatter**：文件开头一段 `---` 的 YAML，`name` 与目录同名（小写字母、数字、连字符，1～64 字），`description` 一两句写“何时用”。
- **正文**：含「步骤 / 判据 / 失败处理」，同一事实只写一处，其余给命令地图指针。

## 核心 Skills（3 套）

| Skill | 入口绑定位置 | 何时用 |
| --- | --- | --- |
| [dispatch-and-watch](dispatch-and-watch/SKILL.md) | `AGENTS.md` 派发方规则 1 | 写规划（含 `plans/*.md` 必备 5 节）、查动态索引填 `context_files` 与跨包 `scope`、调 MCP `dispatch_task` 派单、`devstack watch` 盯进度及当单 `amend` 去重 |
| [independent-review](independent-review/SKILL.md) | `AGENTS.md` 派发方规则 1 | 审送审任务：跑 `review(action="brief")` 取主分支红线与「新增函数全仓近似符号线索」，按 `low` / `medium`（派发方直审） / `high`（独立 worktree 子代理）三档分层核实后 `review(action="record")` 并走 `ship` 合并 |
| [rewrite-and-parity](rewrite-and-parity/SKILL.md) | `rules-kit/constraints.md` `C-020` | 大模块重写、跨语言迁移或核心链路重构前：过 ROI 3 问、立五张旧源码能力基线表、守单一契约与异常矩阵、跑无 mock 真实链条与空库冷启动验收 |

## 专项操作单（1 份 Runbook）

| Runbook | 入口绑定位置 | 何时用 |
| --- | --- | --- |
| `rules-kit/docs/runbooks/code-cleanup.md` | `rules-kit/preferences.md` 审查与合并节 | 删死代码、去重、瘦身时：先只读审计列调用方证据清单，再单模块样本验证、小批删除 |

所有 CLI / MCP 命令速查见 `rules-kit/base/commands.md`。
