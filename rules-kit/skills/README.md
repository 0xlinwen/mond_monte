# skills — 可复用操作经验

仓库内技能，按需读取。随模板同步到 `rules-kit/skills/<名字>/SKILL.md`（项目私有技能放 `skills/<名字>/SKILL.md`）。

- **frontmatter**：文件开头一段 `---` 的 YAML，`name` 与目录同名（小写字母、数字、连字符，1～64 字），`description` 一两句写“何时用”。
- **正文**：含「步骤 / 判据 / 失败」；何时用只写在 description，正文不重复；一行一条规则、附一句理由。

| Skill | 何时用 |
| --- | --- |
| [doc-style](doc-style/SKILL.md) | 写文档/提示词时保持简短 |
| [map-and-checkpoints](map-and-checkpoints/SKILL.md) | 主动查「模块目录 + 调用链」双地图（`memory_context`/`peek`/`devstack arch map`/`devstack arch flow`）、改完同更地图并配套 `.devstack.json`/门禁检查点（`B-005`） |
| [rewrite-and-parity](rewrite-and-parity/SKILL.md) | 大模块重写、跨语言迁移或核心链路重构前：立五张能力基线表、守单一契约与异常矩阵、跑无 mock 真实链条、零覆盖清零与干净环境冷启动验收（`B-009` / `C-020`） |
| [architecture](architecture/SKILL.md) | 写 / 更新全局架构图 `architecture.json`（还没有或做了结构性改动） |
| [independent-review](independent-review/SKILL.md) | 审送审任务：先跑 `review(action="brief")` / `devstack audit-brief` 取等级和简报，按低 / 中 / 高审查，复跑复现后再 `review(action="record")`，走 `ship` 合并 |
| [dispatch-and-watch](dispatch-and-watch/SKILL.md) | 写规划、拆任务、派任务给执行端：写规格、调 MCP `dispatch_task` 派单、用 `wait_event` / `message(action="read")` 盯进度 |
| [ui-mockup-first](ui-mockup-first/SKILL.md) | 改所有者看得到的界面前：划范围、真实渲染出前后对比图等确认 |
| [perf-measure](perf-measure/SKILL.md) | 优化速度、测性能时：按真实任务分阶段计时、先量再改，模拟延迟再真实网络实测 |
| [curator-conflicts](curator-conflicts/SKILL.md) | 审整理者任务里的“冲突”：先跑 `review(action="brief")`，逐条核实出处，误报写 `review(action="record")`，真冲突交所有者 |
| [remote-sign](remote-sign/SKILL.md) | 用远程连接器调要签名的工具：两步签名，签前核对待签内容 |

所有 CLI / MCP 命令速查见 `rules-kit/base/commands.md`。
