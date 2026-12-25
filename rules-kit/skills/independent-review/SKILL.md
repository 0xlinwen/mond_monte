---
name: independent-review
description: 派发方审送审任务（review 状态）时用：先跑 review(action="brief") 取审查等级、主分支红线与新增函数近似符号线索，按 low / medium / high 三档真正分层审查，核实后 review(action="record") 并走 ship 合并。
---

# Skill: independent-review

**按风险与隔离度三档分层**：`low` 与符合执行隔离条件的 `medium` 由派发方直审 `review(action="brief")` 简报；`high` 必须在独立临时 `git worktree` 中派独立审查子代理，不触碰派发方当前分支。

## 步骤
1. **拉取标准审查简报并定档**：调 MCP `review(action="brief", workspace=..., id=...)`（批量传 `ids=[...]`，1..10 项）或本地 `devstack audit-brief <任务>`，自动拼接主分支 `REVIEW.md` 红线、升级判定与顶部的「新增函数全仓近似符号线索」。等级只升不降，分三档执行：
   - **`low`**（纯文档 / 知识 / 配置 / 白名单测试 / 下游 `devstack rules sync` 镜像同步）：派发方核对 `scope` 无越界后，直接调 `review(action="record", verdict="approved", head_sha=<40位SHA>, ship=true)` 记录并合入。
   - **`medium`**（普通业务代码，净改动 `< 150` 行且 `<= 5` 个文件、执行端隔离 `assignee != dispatcher`、且桥 `verify_result.ok == true`）：因派发方会话本身已独立于远端执行者（`auditor != assignee`），派发方**直接**审阅简报中的完整 diff 与顶部「新增函数全仓近似符号线索」（按 `C-017` 用 `peek` 点读候选既有函数比对）及下方必查四项，确认无误后直接调 `review(action="record", verdict="approved", head_sha=<40位SHA>, ship=true)`——**免再套一层审查子代理、免再建第二个临时 `git worktree`**。
   - **`high`**（触碰鉴权/加密/动态码 OTP/密钥/OS 沙箱/合并锁门禁/`REVIEW.md`/`protected_paths`，或 `>= 150` 行 / `> 5` 个文件的跨模块改动，或派发方本地自改无执行端隔离，或 `medium` 但 `verify_result.ok != true`）：**必须**按第 2 步在独立临时 `git worktree` 中派独立审查子代理，并查清改动函数的全量调用方。
2. **审查核对要点（`medium` 派发方直审与 `high` 独立子代理共用；`high` 须给完整 40 位基线与 `head_sha`，用 `git worktree add <临时目录> <head_sha>` 独立检出，审完 `git worktree remove`）**：
   - **默认信任桥验证，逐行读完整 diff**：当桥上报 `verify_result.ok == true` 且命令已覆盖本次改动时，默认不重跑测试（全量由 `ship` 跑）；仅在 `ok != true`、命令漏覆盖、发现疑点需验证或核对跨 OS 差异时按需局部复跑，挂了即退回。桥或主控门禁已跑绿时严禁在审查内重跑全量编译/测试或写百行长文，核对无误直接给 `approved`（有问题仅列阻塞项 `文件:行`）。
   - **核对「新增函数全仓近似符号线索」（`C-017`）**：程序已自动将本分支新写函数与全仓近似函数列在简报顶部，审查员必须用 `peek` 点开候选既有函数对比实际逻辑——若只是名字有点像但做的事完全不同，说明后正常放行；若确属同一逻辑写了第二套（哪怕原函数在本单 `scope` 之外），必须打回 `changes_requested` 标 `[做法不当]`，写明应与哪个既有函数合并抽共用。
   - **重点核对与必查四项（只查不默写八股）**：核对改动在 `scope` 内、主线场景与异常边界无漏（`high` 须核全量调用方）、安全红线未放宽、无偷改测试与静默吞错、跨边界单一契约无新增 compat shim（`C-020`），并逐项核查**必查四项**（均无问题时免逐条默写，直接给 `approved`；仅命中问题时按阻塞项指出）：① 对外能力或架构约束决定变化是否已同步说明文档（`B-005`）；② 已对照简报「新增函数全仓近似符号线索」用 `peek` 查看源码比对，确认本次无重复造轮子、无多重实现（`C-017`）；③ 同一报错/踩坑第二次出现时是否已记入 `PITFALLS.md`（`C-006`）；④ 所有者在任务中新定的规矩是否已写进 `CONSTRAINTS.md` 或 `PREFERENCES.md`。
   - **只报三类问题**：会破坏主线场景的真实缺陷、真实可用的红线漏洞、明显的补丁式腐化与重复造轮子（口径见 `rules-kit/preferences.md`）；不报空想边界，不报风格/命名偏好。
3. **结论与记录**：`high` 子代理只返回 `approved` 或 `changes_requested`（问题逐条给出 `文件:行`、复现命令、实际输出与应有输出，由派发方复现核实）。确认后调 `review(action="record", workspace=..., id=..., verdict="approved"|"changes_requested", head_sha=<40位SHA>, notes=..., items=[...], ship=...)`（批量记录传 `records=[...]`，每项含 `id`/`verdict`/`head_sha`/`notes`/`items`；同根因合并为一条）。
4. **返工、当单扩 `scope` 去重与两轮上限（`C-018`）**：`changes_requested` 意见写清具体改法（可附 `items` 结构化清单自动拼为编号项供执行端收尾逐条对账），开头标唯一主因标签：`[漏调用方]` / `[测试未跑]` / `[做法不当]` / `[需求变更]` / `[规格不清]`；若因缺公共包权限导致重复造轮子，派发方同步 `tasks(action="amend")` 补齐公共包 `scope` 退回原会话一次性抽共用。`high` 返工回来续用首轮审查子代理，仅核对两次提交间改动与首轮问题；两轮后仍未过停审交**所有者**拍板。
5. **合并**：全部 `approved` 时派发方可在 `review(action="record", ..., ship=true)` 一步触发合入，或单独走 `devstack ship` / MCP `ship` 以 merge commit 合并关单；几行能改好的非高危小问题（措辞/注释/明显小 bug）可在合并时直接补齐并写进 PR，涉及安全/权限/合并关口照旧打回。

## 判据
- `medium` / `high` 的必查四项与「新增函数全仓近似符号线索」已逐一经 `peek` 核实；`high` 须在独立临时 `git worktree` 核完改动函数全量调用方，每条阻塞问题均已复现并附实际输出，零发现为正常结论。
- 结论严格为 `approved` 或 `changes_requested`，记录的 `head_sha` 与分支头 40 位一致。

## 失败处理
- `high` 复现跑不出子代理所述结果：退回子代理重给复现步骤，不猜测。
- `high` 临时 worktree 建不起来：写进审查结论，不退回共用检出强审。
- 返工两轮仍未通过：按 `C-018` 停审交**所有者**定夺，不开第三轮。
