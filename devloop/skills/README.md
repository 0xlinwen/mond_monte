# skills — 可复用操作经验

仓库内技能，按需读取。原件只有一份：`devloop/skills/<名字>/SKILL.md`。

- **frontmatter**：文件开头一段 `---` 的 YAML，`name` 与目录同名（小写字母、数字、连字符，1～64 字），
  `description` 一两句写“何时用”（1～1024 字）。
- **两层软链接**：仓库根 `.agents/skills/<名字>`、`.claude/skills/<名字>` 指向 `../../devloop/skills/<名字>`，
  让 Claude Code、Codex、Copilot 自动找到；链接随仓库提交。
- **正文**：含「步骤 / 判据 / 失败」；何时用只写在 description，正文不重复（两处会分叉）；一行一条规则、附一句理由，只写这个场景要的，通用知识不写。

| Skill | 何时用 |
| --- | --- |
| [devctl-loop](devctl-loop/SKILL.md) | 在本仓库领任务、开发、收尾 |
| [doc-style](doc-style/SKILL.md) | 写文档/提示词时保持简短 |
| [architecture](architecture/SKILL.md) | 写 / 更新全局架构图 `devloop/architecture.json`（还没有、`devctl arch check` 报错或提示没登记、做了结构性改动） |
| [independent-review](independent-review/SKILL.md) | 审送审任务：先跑 audit_brief 取等级和简报，按低 / 中 / 高审查，复跑复现后再 audit，走 ship 合并 |
| [dispatch-and-watch](dispatch-and-watch/SKILL.md) | 写规划、拆任务、派任务给执行端：写规格、`hub call dispatch_task` 派、挂监视、用 wait_event / read_messages 盯进度，含 ADR-0068 常驻派发线边界 |
| [ui-mockup-first](ui-mockup-first/SKILL.md) | 改所有者看得到的界面前：划范围、真实渲染出前后对比图等确认 |
| [perf-measure](perf-measure/SKILL.md) | 优化速度、测性能时：按真实任务分阶段计时、先量再改，模拟延迟再真实网络实测 |
| [curator-conflicts](curator-conflicts/SKILL.md) | 审整理者任务里的“冲突”：先跑 audit_brief，逐条核实出处，误报写 audit，真冲突交所有者 |
| [remote-sign](remote-sign/SKILL.md) | 用远程连接器调要签名的工具：两步签名，签前核对待签内容 |

新增 skill：一个目录一个 `SKILL.md`，按上面的 frontmatter 和正文格式写；再在仓库根建两条相对链接
（`ln -s ../../devloop/skills/<名字> .agents/skills/<名字>`，`.claude/skills/` 同），两条一起提交。
