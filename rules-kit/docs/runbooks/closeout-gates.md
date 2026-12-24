# 收尾关口、合并流水线与规划规范

> 状态机与程序收尾机制见 `rules-kit/PROTOCOL.md`；完整 CLI 参数见 `rules-kit/base/commands.md`。

## 一、收尾关口（`track(action="done")` / `ship(merged=...)`）

派发方关单时可附收尾四项（省略时按改动自动推断）：

| 字段 | 填什么 | 校验说明 |
| --- | --- | --- |
| `docs` | 同步修改的文档路径，或 `"无需更新：<理由>"` | 改代码漏同步文档时提示 |
| `pitfalls` | 新记踩坑编号，或 `"无"` | 填写编号须在 `knowledge/PITFALLS.md` 真实存在 |
| `rules` | 新写入的约束编号或 `PREFERENCES:<原文片段>`，或 `"无"` | 核对是否真实落盘 |
| `plan_step` | `<规划名>#<序号>`，或 `"不属于规划"` | 显式传入时自动勾选规划步骤 |

## 二、合并流水线（`devstack ship` / MCP `ship`）

1. **同步主干与零 `audit_gap`**：自动快进主干；除低审免审任务外须存在最新 `verdict=approved` 独立审计且 40 位 `head_sha` 与分支头一致。
2. **试合与全量验证**：在临时 worktree 中以 `--no-ff` 试合入 `origin/main` 并跑全量测试；遇冲突立即中止并列冲突文件。
3. **常用合并命令**：
   - 查候选：`devstack ship --ready [--limit N]`
   - 单/批量合：`devstack ship <任务ID>` / `devstack ship --batch A,B,C [--test-cmd "<全量测试命令>"] [--dry-run]`
   - 合后关单：`devstack ship --merged A=<sha>,B=<sha>`
   - 远程合并：MCP `ship` 签发 `【合并任务】` 由云端 `devstack repohost` 验签以 merge commit 合入 `main` 并回传回执。
4. **严格禁止**：禁止无 `approved` 审计强关；禁止 squash/rebase 改写已审计提交历史；禁止未授权删基线测试或夹带凭据。

## 三、规划文件与竖排架构图规范

规划置于 `plans/<名字>.md`，可选附同名 `plans/<名字>.svg`，合并后自动同步至面板「规划」页：

- **状态值**：`进行中` / `待开始` / `已搁置` / `已完成`。
- **必备 5 节**：「目标」「参考」「依赖与并行（含跨步 `接口：` 约定）」「步骤」「已定的决定」。
- **步骤写法**：使用 Markdown 复选框 `- [ ] `，每行写做什么、`改：<文件清单>`、`依赖：第 N 步/无`、`实测：<场景 → 判据>`；单步代码文件达 `.devstack.json` `large_code_files`（阈值与拆派口径见 `rules-kit/constraints.md` `C-016`）须拆分或写明不拆理由。
- **规划 CLI**：`devstack plan list` / `devstack plan tick <规划名>#<序号>`（全勾自动连同 `.svg` 归档至 `archive/`） / `devstack plan idle`。
- **SVG 图规范**：`viewBox` 建议宽 400 竖排，节点加 `data-step="N"` 供面板动态着色，不使用 `<use>` 与内联脚本。

```markdown
# 订单风控限额
状态：进行中
## 目标
在下单入口拦截超限仓位并可视化展示当前限额。
## 参考
- 示例开源风控引擎：借鉴规则表驱动校验，不借其分布式锁组件。
## 依赖与并行
- 第 1、2 步互不依赖，同批并行派发。
- 接口：`RiskCheck(order) -> {allowed: bool, reason: string}`。
## 步骤
- [ ] 1. 实现限额校验与单测；改：src/risk/limit.ts、src/risk/limit.test.ts；依赖：无；实测：超限订单 → 返回 allowed=false
- [ ] 2. 前端表单接入限额提示；改：src/ui/order-form.ts；依赖：无；实测：输入超限数量 → 显示阻断提示
## 已定的决定
- 风控配置缺失时默认 fail-closed 拒绝下单。
```

## 四、自记任务、持续脚本（`track`）与独立审查
- 派发方自办事一律用 `track(action="upsert")` 记在面板，`until` 仅在关联任务全部 `done` 时自动结单（有取消项需手工 `track(action="done")`）。
- 后台持续运行脚本用 `track(action="upsert", kind="script", host=...)` 挂在「执行中」持续跟踪，不走代码审合，停机/跑完后经 `track(action="done")` 或面板抽屉快捷按钮结单。
- 派发方自己的代码改动同样须经独立审查（审查子代理或 `review(action="spawn")`），通过后再走 `ship` 合并，绝不自审自批。
