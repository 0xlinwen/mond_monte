# 任务规格参考模板（MCP `dispatch_task`）

> 实际任务统一经 MCP `dispatch_task` 或 `devstack call dispatch_task --file task.json` 创建（以云端 `devstack server` 为唯一真相，`B-002`），不手写本地状态文件。

```json
{
  "workspace": "/acme/<repo>",
  "assignee": "dev-1",
  "title": "动词开头的一句话目标",
  "plan": [
    "直接复用 context_files 中的现成辅助函数，在目标入口补齐限额校验逻辑",
    "补齐正常与异常边界路径单测，确认无回归"
  ],
  "acceptance": [
    "A1 可观察、可执行的业务结果与边界行为",
    "A2 目标文件与受影响测试/说明文档同步更新，无越界改动与重复造轮子",
    "A3 verify 命令全绿，零新增静态检查警告"
  ],
  "scope": [
    "src/<module>/<file>",
    "src/<module>/<file>.test"
  ],
  "context_files": [
    "src/shared/<existing_helper>"
  ],
  "avoid": [
    "无关高危路径（如有）"
  ],
  "verify": [
    "<项目静态检查命令> && <受影响测试命令>"
  ],
  "plan_step": "<规划名>#<序号>",
  "review_level": "medium",
  "retest": [
    "按分层 C-021 仅跨节点沙箱/鉴权/运行态边界或需线上验证的规则门禁变更填写：1 正 + 1 负实效核验步骤（普通门禁同单锁正负单测，纯文档/下游 rules sync 免填）"
  ],
  "depends_on": []
}
```

## 填写要点
- **先查动态索引防重（`C-017`）**：派前先用 `memory_context(section="arch")` / `devstack arch map|flow` + `peek(symbols=...)` 核实模块依赖树与既有函数；只读参考或直接调用的现成公开函数路径填入 `context_files`（简报自动注入其 AST 函数签名大纲），需跨包抽共用时当场把「公共包 + 原模块 + 目标模块」一并纳入 `scope`。
- **范围按 `git grep` 定**：把锁旧行为的测试、调用方与受影响说明文档一并列进 `scope`。
- **免审条件**：仅不改代码的只读调查/运维部署任务可设 `"auto_close": true`。
- **规则/门禁分层验证（`C-021`）**：改程序门禁/检查点、`CONSTRAINTS.md`、`REVIEW.md` 或 `.devstack.json` 拦截规则时在同任务补齐 1 正 + 1 负自动化单测（触碰跨节点 OS 沙箱/鉴权/运行态边界另填 `retest` 做合并后线上探针）；纯文档、偏好与下游 `rules sync` 由 `devstack rules check` 校验免 `retest`。
