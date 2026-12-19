# 统一标准流程地图（base/workflow）

> **所有仓库（`coding` / `general` / 自定义套件）共用同一套标准流程与命名约定**。
> 具体 CLI 命令与 MCP 参数见 `rules-kit/base/commands.md`；硬红线见 `rules-kit/base/constraints.md`。

---

## 一、六大标准闭环速查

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
单点小修 ──→ 直接 MCP dispatch_task / run_command 派单
大块工作（多模块 / ≥4 文件 / 跨仓库）
  ──→ 先写规划 devloop/plans/<名字>.md（含「依赖与并行」+「接口：」）
  ──→ 互不依赖步骤同批全派（有依赖填 depends_on）
  ──→ 派发方自己做的事用 track / track_done 记在面板，需所有者拍板用 ask_owner
```
- 派前必做：先查项目 `ARCHITECTURE.md` / `devloop/architecture.json` 与源码 `git grep`，把**已定位文件:函数**、**精确 `scope`**、**可执行 `verify`** 写进规格；不改代码的调查/核对任务设 `auto_close: true`。

### 3. 执行与收尾门禁（执行端 `devstack bridge`）
```text
devstack bridge 拉单并 RSA-2048 验签
  → 建独立隔离克隆 + 写入 .devstack-brief.md
  → 执行者只改 scope 内文件、跑相关测试、提交并写 .devstack-summary.json
  → 桥程序收尾：合最新 origin/main → 跑 verify → 校验 scope 边界 → 推 dev/<task-id> → 置 review
```
- 遇到越界、需求歧义、与 `ARCHITECTURE.md` 冲突或两种方案均失败 → 立刻置 `blocked` 并写清原因（`input` / `failed`），不绕开硬做。

### 4. 审查与安全合并
```text
派发方运行 MCP audit_brief 或本地 devstack audit-brief <任务ID>
  ├─ low（仅文档/知识/配置）──→ 派发方核对范围后直接 audit(approved)
  └─ medium / high（改 REVIEW.md 强制升 high）
       ──→ 独立审查（读主分支 REVIEW.md 红线 + 完整 diff，最多 2 轮，2 轮未决交所有者）
       ──→ MCP audit(verdict="approved", head_sha=<40位SHA>)
  ──→ 合并：本地 devstack ship <任务ID> 或面板/MCP 发签名【合并任务】由 repohost 无冲突试合并以 --match-head-commit 合并
  ──→ task.merged 关单 + 勾选规划步骤
```

### 5. 记忆沉淀与规则回流（从单项目升格到通用库）
```text
本项目经验 ──→ 写入项目私有文档（CONSTRAINTS.md 的 PC-xxx / knowledge/PITFALLS.md / DECISIONS.md）
  ↓（发现跨项目通用）
devstack rules promote <仓库路径> <规则ID> --to <套件名|base> --kit-repo 0xlinwen/devstack-kits
  → 自动扫描密钥 → 分配下一个 B-/C-/K- 编号 → 向 0xlinwen/devstack-kits 提 PR
  → 合并后 60 秒内 repohost 自动拉取镜像 → 其他项目 devstack rules sync 一键获取
```

### 6. 创建自定义新套件（零改 Go 代码）
```text
devstack rules new-kit <新套件名> --out <devstack-kits>/kits --extends base --desc "<说明>"
  → 编辑 kits/<新套件名>/kit.json（配置 capabilities / check）与 Markdown 规则
  → git push 到 0xlinwen/devstack-kits
  → 62 的 devstack repohost 60 秒内自动同步 → 面板「新建项目」立刻出现新套件选项
```

---

## 二、信息冲突裁决优先级（统一标准）

当多处文档说法不一致时，严格按以下顺序裁决（高优先级覆盖低优先级）：
1. **源码与实时运行态**（`B-003` / `C-019`：一切涉及程序行为的问题以真实源码与实测输出为准）
2. **项目私有红线与架构**（`ARCHITECTURE.md` / `CONTEXT.md`、`CONSTRAINTS.md`、`REVIEW.md`、`AGENTS.md`「项目专属」节）
3. **当前任务简报**（`.devstack-brief.md`）
4. **模板库规则与手册**（`rules-kit/base/` 与 `rules-kit/`）
5. **历史任务交接与旧代码注释**（仅作历史参考）

## 三、文档地图同步规范（防漂移）
每次改动涉及以下 4 类变化时，必须在同一个任务里同步更新对应地图（`C-014`）：
- **新增/改名目录或核心模块** → 同步更新项目 `ARCHITECTURE.md` 的模块地图与 `devloop/architecture.json`。
- **新增/修改 CLI 子命令、MCP 工具或 RPC 动作** → 同步更新 `devstack-kits/base/commands.md`。
- **新增/修改审查红线或门禁** → 同步更新 `REVIEW.md` 与 `rules-kit/docs/规则地图.md`（修改 `REVIEW.md` 自动触发高审）。
- **新增/升级套件** → 推送 `0xlinwen/devstack-kits` 并更新 `devstack-kits/README.md`。
