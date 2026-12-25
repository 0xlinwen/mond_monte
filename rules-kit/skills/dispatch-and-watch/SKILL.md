---
name: dispatch-and-watch
description: 派任务给执行端（MCP dispatch_task / command(action="run") 或 devstack call）、写规划、拆任务、盯进度时用：查动态索引给准 context_files 与 scope、按逻辑线拆、派完挂监视并处理卡住与当单去重。
---

# Skill: dispatch-and-watch

## 步骤
1. **信息按需给准**：执行端是全新会话，只给完成任务必需的信息（做什么、文件与函数位置、验证命令、安全红线、直接相关踩坑），其余给路径按需查阅；查位置同轮并发（`batch` / `peek(items=[...])`），不逐轮串行。
2. **大块工作写规划拆任务（仅 `plans/<名字>.md`，免手写 `.svg`）**：仅多批次、跨多模块或跨仓库的大块工作（真实源码文件数 `>= large_code_files`，默认 12，不含 `rules-kit/`、文档与配置；口径见 `rules-kit/constraints.md` `C-016`）才建 `plans/<名字>.md` 与 `track` 总控单（流程图由程序按步骤渲染，不手写同名 `.svg`）；单批 2～3 个并行任务直接走 `dispatch_task`（`items`）派发，免先建规划文件。规划每步即一个任务（一条逻辑线上的一个行为变化，验收 ≤ 3 条），新模块先查 2–3 个同类优秀项目写入「参考」节；新建 CLI、API 或工具接口时在「依赖与并行」的 `接口：` 行明确单一强类型声明或注册表来源（`C-020`）。必备 5 节格式示例（状态取 `进行中` / `待开始` / `已搁置` / `已完成`）：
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
3. **中大型重构先锁验收**：重构或协议迁移先派前置小任务写端到端/差分验收测试并合入 `main`，后续实现任务 `depends_on` 依赖它并将该验收文件列入 `avoid` 锁死断言。
4. **定范围、查现成函数与影响面（`C-017`）**：定 `scope` 前先调 `memory_context(section="arch", query=...)` 看程序生成的模块依赖树与公共包已有函数，并用 `peek(symbols=...)` / `peek(grep=...)` 搜核心动作词查重：① 有现成公开函数可调时，把该文件路径填进只读参考字段 `context_files` 并在 `plan` 写明「直接调用 `<路径>` `<函数名>`」；② 其他业务包已有类似私有函数、需要抽出来共用时，当场把「公共包 + 原业务包 + 本次目标包」一起放进 `scope`（严禁只给单边窄 `scope`）；③ 修改已有函数时在 `plan` 写明「调用方：文件:函数」确保同步改齐；按全仓 `git grep` 纳入注册点、锁旧行为测试与受影响说明文档，点名但不改的文件进 `avoid`（与 `scope` 互斥）。
5. **同批并行派单与拍板即入队**：按规划与接口约定，用 `dispatch_task`（支持 `items` 批量 1..10 单，组内可用 `ref` 命名并在 `depends_on` 用 `#1..#N` 或 `#<ref>` 引用）把互不依赖与带依赖步骤一次全派进 `ready`；新需求拍板即当场落规划或带 `depends_on` 提前入队，防会话压缩丢失细节。
6. **统一规格与 `dispatch_task` 结构化参数**：通过 MCP `dispatch_task` 传参（单任务核心参数：`workspace`、`assignee`、`title`、`plan`、`acceptance`、`scope`、`context_files`、`verify`；按需可选：`summary`、`depends_on`、`avoid`、`split_reason`、`retest`、`model`、`agent`、`design`、`review_level`、`secrets`、`plan_step`、`for_task`、`auto_close`；批量传 `items` 含 `ref`）。文件与函数位置统一经 `scope` 与 `context_files` 结构化传入，验证命令写入 `verify`（免在 `plan` 首条套写格式前缀八股）。改代码任务 `verify` 首条跑 `knowledge/ENVIRONMENTS.md` 登记的静态检查与受影响测试，只读/调研任务设 `auto_close: true` 且 `verify` 用 `git diff --quiet HEAD`；`design` 审批单号仅在 `scope` 修改 `REVIEW.md`、`CONSTRAINTS.md` 或项目显式配置的 `policy.design_paths` 时必填（常规同步 `ARCHITECTURE.md`、改 `scripts/` 或下游 `rules-kit/` 镜像同步免填 `design`）；按分层 `C-021`，仅非纯文字的规则/门禁/红线变更填 `retest`（纯文档、偏好、Skill 措辞与下游 `devstack rules sync` 免填）。
7. **盯进度与本机命令优先**：有本机 shell 挂 `devstack watch --alerts`（并发多任务汇聚用 `--wait-all --task ...`），严禁用 `schedule` 定时轮询替代 WS；查本机状态/日志优先 `command(action="run")`，超出白名单派只读免审任务，仅高风险生产变更或宿主机重启通知所有者并附可执行命令。
8. **派出后调整与当单合并去重**：送审前改方向或范围先 `tasks(action="amend")` 更新规格再 `message(action="post", interrupt=true)` 打断续跑；若执行端发现 `scope` 外已有同类实现置 `blocked` 请求扩范围，或送审阶段被审查员抓出多重实现，派发方当单调用 `tasks(action="amend")` 补上公共包 `scope`，让原执行会话当场抽共用改干净再合入 `main`，绝不先放行再留以后清理；取消任务用 `tasks(action="cancel")` 并先核对下游 `depends_on`。
9. **收尾、审合与规划归档**：送审后按 `independent-review` 审；派发方自改同样须经独立审查再走 `devstack ship` / MCP `ship`，绝不自审自批。规划末步 `devstack plan tick <规划名>#<序号>` 归档时可按需附 `--audit-summary` 写入结项复盘（`C-016`）；归档后再 `track(action="done")` 关总控单。

## 派前自查判据
- 已查 `memory_context(section="arch")` 与 `peek(symbols=...)`：可复用的只读路径已入 `context_files`，需抽共用的公共包已一并纳入 `scope`，与 `avoid` 不重叠。
- 新增或收紧限制（上限/阈值/超时/门禁）或跨模块设计前，已列「现在 / 改后」表与事前纠偏 4 问交所有者确认（`D-12`）。
- 长会话压缩前已用 `note(action="handoff_append", title="派发方交接 <ws>")` 写入 ≤800 字 4 段短交接。

## 失败处理
- 点名文件漏在 `scope`/`avoid`/`context_files`：用 `tasks(action="amend")` 修正规格，不放宽边界或让执行端复制粘贴绕过。
- 监视中断或久无动静（>5 分钟）：用 `tasks(action="pending")` / `devstack wip` 查回现场并跟进，不等 1 小时兜底。
