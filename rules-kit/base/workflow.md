# 统一标准流程地图（base/workflow）

> **所有仓库（`coding` / `general` / 自定义套件）共用同一套标准流程**。
> 具体 CLI 与 MCP 参数见 `rules-kit/base/commands.md`；硬约束见 `rules-kit/base/constraints.md`。

---

## 一、六大标准闭环速查

### 1. 开新项目与选套件
```text
面板「＋ 新建 → 新建项目」选套件（coding / general / 自定义）
  → 签名【新建项目】 → devstack repohost 建仓 + 同步 rules-kit/ 与 .kit.json + 建工作区
  → 补齐项目私有起点文档（coding: ARCHITECTURE.md / CONSTRAINTS.md / REVIEW.md；general: CONTEXT.md / CONSTRAINTS.md）
```
- 命令行初始化或切换套件：`devstack rules sync --kit <coding|general|自定义> --kit-repo 0xlinwen/devstack-kits <仓库路径>`（**私有文档永不覆盖**）。

### 2. 规划与拆派任务（派发方）
```text
单点小修 ──→ 直接 MCP dispatch_task / command(action="run") 派单
大块工作（多模块 / ≥4 文件 / 跨仓库）
  ──→ 先写 plans/<名字>.md（目标 / 参考 / 依赖与并行含接口 / 步骤 / 已定的决定）+ 同名竖排 plans/<名字>.svg（data-step="N"）
  ──→ 互不依赖步骤同批全派（绑定 plan_step，有依赖填 depends_on）
  ──→ 自办记 track(action="upsert")，需拍板用 owner(action="ask")
```
- 派前先查项目双地图（`memory_context` / `devstack arch map` / `devstack arch flow` + `peek`），多个独立只读查询走 `batch`（`B-008`）；提规则/流程/架构/限制变动前先列「现在 / 改后」对比表（`base/preferences.md`）。

### 3. 执行与收尾门禁（`devstack bridge`）
```text
devstack bridge 拉单并 RSA-2048 验签 → 建任务 worktree + 独立隔离克隆 + .devstack-brief.md
  → 执行者只改 scope 文件、跑验证、提交并写 .devstack-summary.json
  → 桥在 worktree 取回提交 → 合最新 origin/main → 校验 scope/删测/verify/extra_checks/地图与引用（B-005/B-006）→ 推分支置 review
```
- 遇到越界、歧义、架构冲突或两种办法均失败 → 立刻置 `blocked` 并写清原因，不绕开硬做。

### 4. 审查与安全合并
```text
review(action="brief") 或 devstack audit-brief <任务ID>
  ├─ low（仅文档/知识/配置）──→ 派发方核对范围后 review(action="record", verdict="approved")
  └─ medium / high（改 REVIEW.md 强制升 high）
       ──→ 独立审查（读主分支 REVIEW.md 红线 + 完整 diff，最多 2 轮，两轮未决交所有者）
       ──→ review(action="record", verdict="approved", head_sha=<40位SHA>)
  ──→ devstack ship 或 MCP ship 验签无冲突合入 main 并关单、勾选规划步骤
```

### 5. 记忆沉淀、规则回流与防老化清理（`B-007` / `C-021`）
```text
本项目经验 ──→ 写入私有文档（CONSTRAINTS.md PC-xxx / knowledge/PITFALLS.md）
  ↓（跨项目通用）
devstack rules promote <仓库路径> <规则ID> --to <套件名|base> --kit-repo 0xlinwen/devstack-kits
  → 自动查重、扫描密钥、分配新编号、向模板库提 PR，并自动标记源条目 status: retired
  → 合并后云端 repohost 60 秒内自动拉取镜像 → 其他项目 devstack rules sync 一键获取
  ↓（coding 套件改规则/约束/门禁时按 C-021 走正反实效验证）
派单必填 retest → 合并部署后完成 1 负（故意违规确认拦停+留痕）+ 1 正（合规放行/产物注入核对）探针 → 取消清理不污染主干
```
- **规则防老化（写入防重 + 指标触发）**：每次 `devstack rules check` 自动校验同层/跨层重叠与模板防私有泄漏；当存在重叠、到期条目、超 90 天未复核或 7 天僵尸/高噪音门禁时，`memory_context` 与 `devstack patrol` 输出单行轻提示，经所有者确认后集中淘汰或 N→1 合并。

### 6. 创建自定义新套件（零改程序代码）
```text
devstack rules new-kit <新套件名> --out <devstack-kits>/kits --extends base --desc "<说明>"
  → 编辑 kits/<新套件名>/kit.json（capabilities / check）与 Markdown 规则
  → 推送 0xlinwen/devstack-kits → 云端 repohost 60 秒内自动同步 → 面板「新建项目」即刻可选
```

---

## 二、信息冲突裁决优先级

1. **源码与实时运行态**（`B-003`：一切程序行为以真实源码与实测输出为准）
2. **项目私有红线与架构**（`ARCHITECTURE.md`/`CONTEXT.md`、`CONSTRAINTS.md`、`REVIEW.md`、`AGENTS.md`「项目专属」）
3. **当前任务简报**（`.devstack-brief.md`）
4. **模板库规则与手册**（`rules-kit/`）
5. **历史任务交接与旧代码注释**（仅作参考）

## 三、项目地图与引用同步规范（`B-005` / `B-006`）
- 新增/改名/删除业务模块、核心目录或跨模块调用链 → 同任务同步更新本仓 `ARCHITECTURE.md`（或 `CONTEXT.md`）+ `architecture.json`（含 `flows` 真实符号），并通过 `devstack arch check --strict`。
- 新增/修改命令、脚本路径、约束或检查点 → 同任务同步文档引用并通过 `devstack rules check .` 确认零死链、零重叠、零私有泄漏。
