# 任务规格参考模板（MCP `dispatch_task`）

> 实际任务统一经 MCP `dispatch_task` 或 `devstack call dispatch_task --file task.json` 创建（以云端 `devstack server` 为唯一真相，`B-002`），不手写本地状态文件。

```json
{
  "workspace": "/acme/<repo>",
  "assignee": "dev-1",
  "title": "动词开头的一句话目标",
  "plan": [
    "已查过：在 <文件> <函数>（行号），当前行为是……，这里改为……",
    "补齐异常与边界路径单测，确认无回归",
    "测试：2 档（跨边界真实回归 + 异常路径单测）"
  ],
  "acceptance": [
    "A1 可观察、可执行的业务结果与边界行为",
    "A2 目标文件与受影响测试/文档同步更新，无越界改动",
    "A3 verify 命令全绿，零新增静态检查警告"
  ],
  "scope": [
    "src/<module>/<file>",
    "src/<module>/<file>.test"
  ],
  "avoid": [
    "无关高危路径（如有）"
  ],
  "verify": [
    "<项目静态检查命令> && <受影响测试命令>"
  ],
  "plan_step": "<规划名>#<序号>",
  "review_level": "medium",
  "retest": "改规则/约束/门禁时必填（C-021）：1 负（故意违规确认拦停+留痕）+ 1 正（合规放行）实效验证步骤",
  "depends_on": []
}
```

## 填写要点
- **代码位置先核实**：派前先用 `memory_context` / `devstack arch map|flow` + `peek` 确认真实路径与函数名。
- **范围按 `git grep` 定**：把锁旧行为的测试、调用方与受影响文档一并列进 `scope`。
- **免审条件**：仅不改代码的只读调查/运维部署任务可设 `"auto_close": true`。
- **规则/门禁变更（`C-021`）**：触碰约束、红线、检查点或门禁时必填 `retest`，合并部署后完成正反实效验证并清理探针。
