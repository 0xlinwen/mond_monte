# 收尾关口、合并流水线与规划规范

## 一、收尾关口（`track(action="done")` / `task_manage(action="close")`）

派发方调用 MCP `track(action="done")` 或 `task_manage(action="close")` 时可提供收尾四项（省略时按任务与改动推断）：

| 字段 | 填什么 | 校验说明 |
| --- | --- | --- |
| `docs` | 同步修改的文档路径，或 `"无需更新：<理由>"` | 改了代码却漏同步文档时提示 |
| `pitfalls` | 新记的踩坑编号（如 `P-031`），或 `"无"` | 若填编号须在 `knowledge/PITFALLS.md` 中存在 |
| `rules` | 新写入的 `C-xxx` / `PC-xxx` 或偏好摘录，或 `"无"` | 核对是否已真实落盘 |
| `plan_step` | `<规划名>#<序号>`，或 `"不属于规划"` | 显式传入时同步勾选对应规划步骤 |

执行端不需要手工调用关单工具：执行者完成代码提交并写入 `.devstack-summary.json`（`summary`、`anomalies`、`durable` 或 `blocked`）后，由 `devstack bridge` 自动执行合最新 `origin/main`、范围与删测校验、`verify` + `.devstack.json` 自定义检查点，全部通过后推 `dev/<task-id>` 并置 `review`。

## 二、合并流水线（`devstack ship` / MCP `ship`）

### 合并前检查
1. **同步主干**：本地 `devstack ship` 自动 `git fetch` 并快进本地 `main`（分叉或脏树直接拒绝，除非显式传 `--allow-dirty`）。
2. **独立审计一致（零 `audit_gap`）**：除 `review_level=low` 免审任务外，必须存在最新一条 `verdict=approved` 的独立审计，且其完整 40 位 `head_sha` 与待合分支头完全一致；审计后又有新提交则直接拦截。
3. **试合与全量验证**：在临时 worktree 中以 `--no-ff` 试合入最新 `origin/main`；发生冲突直接停止并列出冲突文件；按 `--test-cmd`（或仓库默认全量测试命令）跑通全量验证。
4. **单任务与批量合并**：
   - 查看可合任务：`devstack ship --ready [--limit N]`
   - 单任务合并：`devstack ship <任务ID> [--pr <PR号>] [--dry-run] [--method merge]`
   - 批量叠合合并：`devstack ship --batch A,B,C [--test-cmd "go test -race ./..."] [--dry-run]`（同棵临时树叠合检冲突、只跑一次全量测试，再逐个合并关单）
   - 面板/远程已合后批量关单：`devstack ship --merged A=<sha>,B=<sha> [--dry-run]`
   - 远程 MCP 合并：调用 MCP `ship` 签发 `【合并任务】`，由 62 上 `devstack repohost` 验签、校验分支头与冲突并以 merge commit 合入 `main`，完成后在运维话题返回 `【合并任务·回执】`。

### 严格禁止
- 禁止无 `approved` 审计强制关单；
- 禁止用 squash / rebase 改写已审计提交历史绕过分支头核对；
- 禁止在未写 `scope` 授权的情况下删除基线已有测试文件或放宽断言；
- 禁止交接或提交中夹带明文密钥、令牌或 Webhook 地址。

## 三、收尾前合 `origin/main`

范围重叠的任务默认并行派发；收尾前由桥或执行者合入最新 `origin/main`：

```bash
git fetch origin && git merge origin/main
```

无冲突时直接继续验证与收尾（桥会自动刷新 `BaseSHA`，确保主干上游提交不被误判为越界修改）；有冲突时在任务会话内合并解决并重跑全部验证。

## 四、规划文件与架构图规范

规划文件放在 `plans/<名字>.md`（支持旧仓库 `plans/` 兼容布局），可选附同名 `.svg` 架构图；`devstack bridge` 与 `devstack repohost` 合并后会自动同步正文与 `.svg` 图到面板「规划」页，并清理已删除的规划。

- **状态值**：`进行中` / `待开始` / `已搁置` / `已完成`。
- **必备章节**：「目标」「参考（同类项目调研）」「依赖与并行（含跨步 `接口：` 约定）」「步骤」「已定的决定」。
- **步骤写法**：每一步一行，包含做什么、`改：<文件清单>`、`依赖：第 N 步/无`、`实测：<场景 → 判据>` 及关联任务号；单步代码文件达到 `large_code_files`（默认 4）须拆分或写明不拆理由。
- **规划 CLI**：
  - 查看规划与进度：`devstack plan list [--dir .] [--all]`
  - 勾选已完成步骤：`devstack plan tick <规划名> <序号> [--note "<说明>"]`（亦兼容 `<规划名>#<序号>`，全勾自动归档 `.md` 与 `.svg` 至 `archive/`）
  - 空闲门禁：`devstack plan idle [--dir .]`（无待派步骤退出 0）
- **SVG 架构图**：节点加 `data-step="N"` 属性供面板动态着色；`viewBox` 建议宽 400 竖排，不使用 `<use>` 与内联脚本。

```markdown
# 记忆页显示架构
状态：进行中
## 目标
所有者在面板上查看每个项目的方向文档、模块结构与规则检查点。
## 依赖与并行
- 第 1、2 步互不依赖，同时派发：第 1 步补服务端镜像回退，第 2 步更新面板展示。
- 接口：`knowledge.get` 返回 `{architecture, preferences, structure: {root, langs, tree}, rules, checkpoints}`。
## 步骤
- 服务端补齐镜像回退与结构统计；改：internal/rules/structure.go、internal/server/handlers_domain.go；依赖：无；实测：空库冷启动请求 knowledge.get → 返回非空架构与语言占比（TSK-0101）
- 面板记忆与文件页接入展示；改：web-src/js/60-memory.js、web-src/js/65-files.js；依赖：无；实测：打开新项目文件页 → 显示本机目录与语言占比（TSK-0102）
## 已定的决定
- 纯文本只读展示，使用 textContent 渲染，不解析原始 HTML。
```

## 五、自记任务（`track`）与审查门禁

- 派发方自己处理的工作一律用 MCP `track(action="upsert")` 建自记任务，状态为 `todo` / `doing` / `review` / `blocked` / `done` / `cancelled`，完成后用 `track(action="done")` 关闭。
- `until` 填关联任务号列表：关联任务全部 `done` 后提示收尾；有取消项时需人工 `track(action="done")`。
- 派发方自己的代码改动同样须经独立审查（审查子代理或 `review(action="spawn")`），通过后再走 `devstack ship` 合并，绝不自审自批。
