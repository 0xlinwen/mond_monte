# 统一标准流程地图（base/workflow）

> **所有仓库（`coding` / `general` / 自定义套件）共用同一套标准流程**。
> 具体 CLI 与 MCP 参数见 `rules-kit/base/commands.md`；硬约束见 `rules-kit/base/constraints.md`。

---

## 一、六大标准闭环速查

### 1. 开新项目与选套件
```text
面板「＋ 新建 → 新建项目」选套件（coding / general / 自定义）
  → 面板向导发 control.send(new_project) → devstack repohost 建仓 + 同步 rules-kit/ 与 .kit.json + 建工作区
  → 补齐项目私有起点文档（coding: ARCHITECTURE.md / CONSTRAINTS.md / REVIEW.md；general: CONTEXT.md / CONSTRAINTS.md）
```
- 命令行初始化或切换套件：`devstack rules sync --kit <coding|general|自定义> --kit-repo 0xlinwen/devstack-kits <仓库路径>`（**私有文档永不覆盖**）。

### 2. 规划与拆派任务（派发方）
```text
单点小修 / 单批 2~3 并行小单 ──→ 直接 MCP dispatch_task（支持 items 批量）/ command(action="run") 派单
多批次 / 多模块 / 跨仓库大块工作（真实源码文件 >= .devstack.json large_code_files，默认 12）
  ──→ 先写 plans/<名字>.md（目标 / 参考 / 依赖与并行含接口 / 步骤 / 已定的决定；免手写 .svg，流程图由程序渲染）
  ──→ 互不依赖步骤同批全派（支持 dispatch_task items 批量含组内依赖，绑定 plan_step，有前置依赖填 depends_on）；新需求拍板即落规划或带 depends_on 提前入队，不留对话悬空
  ──→ 自办记 track(action="upsert")，后台持续运行脚本记 track(action="upsert", kind="script", host=...) 挂「执行中」持续追踪，需拍板用 owner(action="ask")
```
- 派前先走 **L0 → L1 → L2 分层按需读取**：先用 `memory_context`（L0 紧凑目录 + 最新交接 + 异常轻提示）定位，再按需 `memory_context(section="arch"|"rules"|"pitfalls", query=...)` 钻取动态 AST 模块依赖树与共用函数索引，最后 `peek(symbols=[...])` / `peek(items=[...])` 精准核对源码；有现成公开函数可复用时将其路径填入 `dispatch_task` 的 `context_files`；多个独立只读查询走 `batch`（`B-008`）；提规则/流程/架构/限制或对外能力变动前先列「现在 / 改后」表（显式包含「说明文档同步项」，不涉及亦须注明原因）与事前纠偏 4 问（`D-12`）。
- 长会话压缩前用 `note(action="handoff_append", title="派发方交接 <ws>")` 写 4 段短交接（≤800 字：`当前基线` / `未决讨论与待拍板` / `已否决方案及原因` / `压缩后第一步`），新会话 L0 自动接回最新一节。

### 3. 执行与收尾门禁（`devstack bridge`）
```text
devstack bridge 拉单 → 建单层沙箱保护任务 worktree + .devstack-brief.md（自动注入 context_files 签名、1 跳依赖签名与近似既有函数清单）
  → 执行者只改 scope 文件、跑验证、提交并写 .devstack-summary.json
  → 桥合入最新 origin/main → 校验 scope/删测/verify/extra_checks/架构与可执行引用（B-005/B-006）→ 推分支置 review
```
- 遇到越界、歧义、架构冲突或两种办法均失败 → 立刻置 `blocked` 并写清原因，不绕开硬做。

### 4. 审查与安全合并
```text
review(action="brief", id|ids=[...]) 或 devstack audit-brief <任务ID>
  ├─ low（纯文档/知识/配置/白名单测试/下游 rules sync）──→ 派发方核范围后 review(action="record", verdict="approved", head_sha=..., ship=true)
  ├─ medium（普通代码 <150 行且 <=5 文件、assignee!=dispatcher 且桥 verify_result.ok==true）
  │    ──→ 派发方直审完整 diff + peek 核近似符号线索（免审查子代理与第二 worktree）──→ review(action="record", ..., ship=true)
  └─ high（鉴权/加密/OTP/密钥/OS 沙箱/合并锁门禁/REVIEW.md/protected_paths，或 >=150 行/>5 文件，或派发方本地自改）
       ──→ 独立临时 git worktree 派审查子代理（核主分支 REVIEW.md 红线 + 全量调用方，最多 2 轮，两轮未决交所有者）──→ review(action="record", ..., ship=true)
  ──→ devstack plan tick <规划>#<末步> [--audit-summary "<复盘结论>"] 归档（未附时输出 C-016 非阻塞提示）→ track(done) 关总控单
```

### 5. 记忆沉淀、规则回流与防老化清理（`B-007` / `C-021`）
```text
本项目经验 ──→ 写入私有文档（CONSTRAINTS.md PC-xxx / knowledge/PITFALLS.md）
  ↓（跨项目通用）
devstack rules promote <仓库路径> <规则ID> --to <套件名|base> --kit-repo 0xlinwen/devstack-kits
  → 自动查重、扫描密钥、分配新编号、向模板库提 PR，并自动标记源条目 status: retired
  → 合并后云端 repohost 60 秒内自动拉取镜像 → 其他项目 devstack rules sync 一键获取
  ↓（coding 套件按 rules-kit/constraints.md C-021 分层验证：纯文档/下游 rules sync 由 rules check 校验免 retest；改门禁/红线/检查点同单补 1 正 + 1 负自动化单测，跨节点沙箱/鉴权/运行态边界补线上 retest）
```
- **规则防老化（写入硬预算 + 7 天数据驱动）**：每次 `devstack rules check` 自动校验同层/跨层重叠、模板防私有泄漏与套件体积/条目硬预算；当存在重叠、到期、超 7 天未复核踩坑、7 天僵尸/高噪音门禁或下游套件落后时，`memory_context` 与 `devstack patrol` 输出单行轻提示，由 `devstack rules report` 生成可勾选「淘汰 / 合并 / 豁免候选表」，经所有者确认后清理；下游仓可用 `devstack rules sync --pr <仓库路径>...` 在独立分支建 PR 升级。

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

## 三、说明文档与可执行引用同步规范（`B-005` / `B-006`）
- 模块归属、依赖树与调用链地图由程序实时 AST 动态派生，不在仓库手工维护静态地图 JSON；新增/调整顶层目录分工、部署拓扑或架构约束决定 → 同任务同步更新本仓 `ARCHITECTURE.md`（或 `CONTEXT.md`），并通过 `devstack arch check --strict`。
- 新增/修改对外能力（CLI/MCP 入口、接口、配置项、主界面）、脚本路径、约束或检查点 → 同任务同步说明文档与引用并通过 `devstack rules check .` 确认零死链、零重叠、零私有泄漏。
