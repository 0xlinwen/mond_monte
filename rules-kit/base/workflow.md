# 统一标准流程地图（base/workflow）

> **所有仓库（`coding` / `general` / 自定义套件）共用同一套标准流程与命名约定**。
> 具体 CLI 命令与 MCP 参数见 `rules-kit/base/commands.md`；硬红线见 `rules-kit/base/constraints.md`。

---

## 一、七大标准闭环速查

### 1. 开新项目与选套件
```text
面板「＋ 新建 → 新建项目」选套件（coding / general / 自定义）
  → 发签名【新建项目】 → devstack repohost 建 GitHub 仓库 + 自动同步 rules-kit/ 与 .kit.json + 建工作区
  → 补齐项目私有起点文档（coding: ARCHITECTURE.md / CONSTRAINTS.md / REVIEW.md；general: CONTEXT.md / CONSTRAINTS.md）
```
- 命令行初始化或升级已有仓库：
  `devstack rules sync --kit <coding|general|自定义> --kit-repo 0xlinwen/devstack-kits <仓库路径>`
- 切换套件（例如从 `general` 升级到 `coding` 或新造的专属套件）直接重新跑 `devstack rules sync --kit <目标套件> <仓库路径>`，**项目私有文档永不覆盖**。

### 2. 规划与拆派任务（派发方）
```text
单点小修 ──→ 直接 MCP dispatch_task / command(action="run") 派单
大块工作（多模块 / ≥4 文件 / 跨仓库）
  ──→ 先写规划 plans/<名字>.md（必备 5 节：目标 / 参考 / 依赖与并行含接口 / 步骤 / 已定的决定）+ 同名竖排架构图 plans/<名字>.svg（节点带 data-step="N"，无 <use>/style/脚本）
  ──→ 互不依赖步骤同批全派（绑定 plan_step，有依赖填 depends_on）
  ──→ 派发方自己做的事用 track(action="upsert") / track(action="done") 记在面板，需所有者拍板用 owner(action="ask")
```
- 派前必做：先查项目「模块目录 + 调用链」双地图（`memory_context` 三层偏好自动装配：账号级 `prefs.get` + 套件偏好 + 项目偏好 / `devstack arch map` / `devstack arch flow` + `peek` / `git grep`），把**已定位文件:函数**、**精确 `scope`**、**可执行 `verify`** 写进规格；多个互不依赖的只读查询（待办/任务/记忆/多文件）按 `B-008` 同轮并发或用 MCP `batch` / `peek(items=[...])` 合并拉取；提流程/规则/审查/架构/限制变动前按 `D-12` 先列「现在 / 改后」对比表并披露影响与触发场景，待所有者确认后再动手；不改代码的调查/核对任务设 `auto_close: true`。

### 3. 执行与收尾门禁（执行端 `devstack bridge`）
```text
devstack bridge 拉单并 RSA-2048 验签
  → 主仓建任务 worktree（checkouts/<任务号>）→ 派生独立隔离克隆（tasks/<任务号>）+ 写入 .devstack-brief.md
  → 执行者在隔离克隆内只改 scope 文件、跑相关测试、提交并写 .devstack-summary.json
  → 桥在 worktree 内只读 fetch 取回提交 → 合最新 origin/main → 校验 scope 边界与删测 → 跑 verify、静态检查与 `.devstack.json` 自定义检查点 → 跑 B-005 地图/调用链符号/新增文件归属拦截与 B-006 可执行引用校验（`devstack rules check`）→ 推 dev/<task-id> → 置 review
```
- 遇到越界、需求歧义、与 `ARCHITECTURE.md` 冲突或两种方案均失败 → 立刻置 `blocked` 并写清原因（`input` / `failed`），不绕开硬做。

### 4. 审查与安全合并
```text
派发方运行 MCP review(action="brief") 或本地 devstack audit-brief <任务ID>
  ├─ low（仅文档/知识/配置）──→ 派发方核对范围后直接 review(action="record", verdict="approved")
  └─ medium / high（改 REVIEW.md 强制升 high）
       ──→ 独立审查（读主分支 REVIEW.md 红线 + 完整 diff，最多 2 轮，2 轮未决交所有者）
       ──→ MCP review(action="record", verdict="approved", head_sha=<40位SHA>)
  ──→ 合并：本地 devstack ship <任务ID> 或面板/MCP 发签名【合并任务】由 repohost 校验提交头一致并无冲突合并
  ──→ task.merged 关单 + 勾选规划步骤
```

### 5. 记忆沉淀、规则回流、五大地图联动与正反实效验证（`B-005` / `B-010`）
```text
本项目经验 ──→ 写入项目私有文档（CONSTRAINTS.md 的 PC-xxx / knowledge/PITFALLS.md / DECISIONS.md）
  ↓（发现跨项目通用）
devstack rules promote <仓库路径> <规则ID> --to <套件名|base> --kit-repo 0xlinwen/devstack-kits
  → 自动扫描密钥 → 分配下一个 B-/C-/K- 编号 → 向 0xlinwen/devstack-kits 提 PR
  → 合并后 60 秒内 repohost 自动拉取镜像 → 其他项目 devstack rules sync 一键获取
  ↓（任何规则/约束/检查点/门禁/入口变更必走自动联动校验 + B-010 实效验证）
派单必填 retest → 同任务同步五大地图 → devstack rules check 自动校验规则↔图谱漏登与引用真伪 → review(action="brief") 自动附「五大地图同步与通用回流必查项」
  → 合并/部署后并行派 1 负（故意违规确认真实拦停 + rule.emit 留痕）+ 1 正（合规放行或核对简报/记忆注入）探针 → 验收后 task_manage(action="cancel") 清理不污染主干
```

### 6. 创建自定义新套件（零改 Go 代码）
```text
devstack rules new-kit <新套件名> --out <devstack-kits>/kits --extends base --desc "<说明>"
  → 编辑 kits/<新套件名>/kit.json（配置 capabilities / check）与 Markdown 规则
  → git push 到 0xlinwen/devstack-kits
  → 62 的 devstack repohost 60 秒内自动同步 → 面板「新建项目」立刻出现新套件选项
```

### 7. 重大重写、跨语言迁移与冷启动验收（`B-009` / `C-020`）
```text
动手前：读旧源码立五张能力基线表（入口 / env 传递链 / 默认值与并发阈值 / 后台与停机生命周期 / 安全边界与错误码）
  → 废弃或降级项先获所有者书面确认（严禁静默丢失）
  → 实现期：单一契约源（禁私造结构与静默吞错）+ 状态机异常矩阵（一次性防重放后置消费、门禁 fail-closed）
  → 交付前：无 mock 真实链条端到端 + 宿主隔离单测 + 跨包 0% 覆盖入口清零
  → 双轨实测：全新空库零旧依赖冷启动 + 目标真实运行环境 + 存量迁移回归
  → 凡修复过的缺陷同任务固化为自动检查点（详见 rules-kit/skills/rewrite-and-parity/SKILL.md）
```

---

## 二、信息冲突裁决优先级（统一标准）

当多处文档说法不一致时，严格按以下顺序裁决（高优先级覆盖低优先级）：
1. **源码与实时运行态**（`B-003` / `C-019`：一切涉及程序行为的问题以真实源码与实测输出为准）
2. **项目私有红线与架构**（`ARCHITECTURE.md` / `CONTEXT.md`、`CONSTRAINTS.md`、`REVIEW.md`、`AGENTS.md`「项目专属」节）
3. **当前任务简报**（`.devstack-brief.md`）
4. **模板库规则与手册**（`rules-kit/base/` 与 `rules-kit/`）
5. **历史任务交接与旧代码注释**（仅作历史参考）

## 三、五大地图联动同步规范（防漂移）
每次改动涉及以下 5 类变化时，必须在同一个任务里同步更新对应地图并通过自动检查点（`B-005` / `B-006` / `C-014`）：
- **① 代码模块与调用链地图**：新增/改名业务目录、核心模块、文件归属或跨模块调用链 → 同步更新 `ARCHITECTURE.md`（或 `CONTEXT.md`）+ `architecture.json`（含 `flows[].steps[].code` 真实符号），并通过 `devstack arch check --strict` 零未归属/零重叠/零死符号校验。
- **② 通用命令与路径地图**：新增/修改 CLI 子命令、参数、MCP 工具或脚本路径 → 同步更新 `devstack-kits/base/commands.md` 并跑 `devstack rules check .` 确认零幽灵命令与死链（`B-006`）。
- **③ 统一标准流程地图**：新增或调整跨项目协作闭环、收尾门禁或重写迁移规范 → 同步更新 `devstack-kits/base/workflow.md`。
- **④ 规则与检查点全景地图**：新增/修改硬约束、审查红线或自动化检查点 → 同步更新 `REVIEW.md`、`rules-kit/docs/规则地图.md` 与 `internal/rules/rules_graph.go`（改 `REVIEW.md` 自动触发高审）。
- **⑤ 新项目初始化地图模板**：调整项目地图骨架或起步检查点 → 同步更新 `devstack-kits/kits/coding/templates/ARCHITECTURE.md` / `kits/general/templates/CONTEXT.md` 并推送 `0xlinwen/devstack-kits`。
