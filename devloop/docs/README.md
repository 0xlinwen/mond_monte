# docs

这个仓库的决策、规格与操作手册。标“框架仓库”的只在框架仓库，不随 kit 发布。

| 目录 | 放什么 |
| --- | --- |
| `adr/` | 有取舍的决策；被取代的进 `adr/archive/` |
| `specs/` | 规格/接口/数据模型 |
| `runbooks/` | 可照做的操作手册 |
| `reports/` | 阶段报告与运维记录 |
| `archive/` | 时点快照（如 2026-12-09 的提示词 / harness 审计报告与基线统计脚本）：不随代码更新，里面的行号以当时为准 |

## 索引

- `runbooks/dispatch-for-executors.md`：派发方用 MCP 派任务、审计、收尾关口、规划
- `runbooks/closeout-gates.md`：收尾四项、收尾前合 main、规划步骤自动勾、结束钩子与进度提醒
- `runbooks/memory-maintenance.md`：长期记忆的整理、版本与回滚、查旧任务记录
- `runbooks/code-cleanup.md`：代码清理先只读审计出证据清单、再小批删；不算删除理由与不删的清单

框架仓库（不随 kit 发布）：

- [设备桥](https://github.com/0xlinwen/devloop/blob/main/devloop/docs/runbooks/device-bridge.md)：安装、令牌、两条线、网页聊天登记、repo-host、常驻、代理、排障
- [本机跑一轮循环](https://github.com/0xlinwen/devloop/blob/main/devloop/docs/runbooks/run-the-loop.md)：交互式 / 无人值守
- [速度问题排查](https://github.com/0xlinwen/devloop/blob/main/devloop/docs/runbooks/speed-method.md)：原理、步骤、失败根因类别、误区
- [规格怎么写](https://github.com/0xlinwen/devloop/blob/main/devloop/docs/specs/README.md)
- [devhub 与本地任务的同步](https://github.com/0xlinwen/devloop/blob/main/devloop/docs/specs/ws-task-center.md)：分工、上下行映射、鉴权
- [改已派任务](https://github.com/0xlinwen/devloop/blob/main/devloop/docs/specs/改已派任务.md)：`amend_task` 的签名、devhub 检查、执行端落地与防重放
- [规则地图](https://github.com/0xlinwen/devloop/blob/main/devloop/docs/规则地图.md)：按类别列出规则原文、出处、适用范围与检查点（由规则清单生成，随 kit 发布）；末尾是面板「记忆 → 规则」的数据接口
- [架构图说明](https://github.com/0xlinwen/devloop/blob/main/devloop/docs/diagrams/README.md)
- [ADR 索引](https://github.com/0xlinwen/devloop/blob/main/devloop/docs/adr/README.md)：被取代 / 过时的在 `adr/archive/`
- [复盘报告](https://github.com/0xlinwen/devloop/blob/main/devloop/docs/reports/README.md)：一个问题牵涉多个任务时的复盘写法
- [2026-12-12 任务变慢](https://github.com/0xlinwen/devloop/blob/main/devloop/docs/reports/2026-12-12-任务变慢.md)：桥主循环阻塞导致收尾与领任务一起停
- [遗留排查报告 2026-11-26](https://github.com/0xlinwen/devloop/tree/main/devloop/docs/reports/legacy-audit-2026-11-26)：话题等历史遗留，入口 `reports/legacy-audit-2026-11-26/README.md`，各区域报告 `reports/legacy-audit-2026-11-26/1-bridge.md`、`reports/legacy-audit-2026-11-26/2-devctl.md`、`reports/legacy-audit-2026-11-26/3-devmcp.md`、`reports/legacy-audit-2026-11-26/4-docs.md`、`reports/legacy-audit-2026-11-26/5-mac-env.md`

规则：一文件一主题；结论先行；过期就删或更新；新建文档登记到上面的索引。
