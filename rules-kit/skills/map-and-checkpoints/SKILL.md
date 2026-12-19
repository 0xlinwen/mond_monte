---
name: map-and-checkpoints
description: 按项目成长阶段主动构建、查阅与更新各类地图（目录树/模块地图、命令/工具地图、规则地图）并配套自动化检查点时使用；空白期不硬造空壳，项目成型时主动建第一版地图，已有地图后改完同更防漂移。
---

# 地图按阶段生长与检查点闭环（B-005）

## 阶段判定（先看项目处于哪一阶段，避免空白期硬造空壳）

- **阶段 0 · 空白起步期**（刚建仓，业务目录 `< 3` 且业务文件 `< 10`）：**不要硬造空目录树或假 `architecture.json`**；只在 `ARCHITECTURE.md`（或 `CONTEXT.md`）写清目标、不做什么即可，检查点默认安静放行。
- **阶段 1 · 成型触发期**（满足任一条即触发：**业务目录 ≥ 3 个**、或 **业务文件 ≥ 10 个**、或 **开始 C-016 多任务拆分**、或 **找代码需要翻超过 2 次目录**）：AI 必须**有意识地主动提出并构建第一版项目目录树与模块地图**（`ARCHITECTURE.md` 目录定位表 + `devloop/architecture.json`），不等所有者口头提醒；`memory_context` 与 `devstack rules check` 也会在越过阈值时自动发出提醒。
- **阶段 2 · 演进维护期**（项目已有目录/模块地图）：执行下方「先查 → 同更 → 配检查点」闭环。

## 步骤

1. **动手前先查地图，不盲搜、不猜命令**
   - 派发方 / 远程 AI：先调 `memory_context(workspace)` 拿到套件开关、静态检查状态、地图成熟度提示、自定义检查点与「模块目录地图（`architecture.json`）」；再顺着模块路径用 `peek(workspace, grep="关键词", path="子目录")` 和 `peek(workspace, items=["文件:函数名", "文件:起-止"])` 精准读源码。
   - 本机 / 执行端 AI：先跑 `devstack arch map [关键词]` 或查 `rules-kit/base/commands.md`、`ARCHITECTURE.md`，再用 `peek` 或定向读文件。
2. **达到阶段 1 时：主动构建第一版项目目录树与模块地图**
   - 梳理现有真实顶层目录与核心业务模块，写入 `ARCHITECTURE.md`（或 `CONTEXT.md`）的「目录定位表 + 高频改动去哪找」。
   - 代码项目同步生成 `devloop/architecture.json`（含 `layers`、`modules`、`edges`、`flows`），并跑 `devstack arch check` 确认零失效路径。
   - 顺手跑 `devstack env check`，在 `knowledge/ENVIRONMENTS.md` 登记静态检查命令，并按需在 `.devstack.json` 登记单仓 `extra_checks` / `protected_paths`。
3. **阶段 2 演进期：识别 4 类必须同任务更新地图的改动（主动做，不等提醒）**
   - 新增/重命名/删除业务模块或关键目录 → 同步更新 `ARCHITECTURE.md`（或 `CONTEXT.md`）+ `devloop/architecture.json`。
   - 新增/重命名/删除 CLI 子命令、MCP 工具或常用 RPC → 同步更新 `devstack-kits/base/commands.md`（并同步镜像）。
   - 新增/调整跨任务规则或红线 → 同步更新 `CONSTRAINTS.md` / `REVIEW.md`（私有）或 `devstack-kits`（通用，用 `devstack rules promote` 回流）。
   - 每加一类会复发的约束 → 同步落盘自动化检查点（`.devstack.json` `extra_checks` / `protected_paths` 或注册表对齐单测），绝不口头「下次注意」。

## 判据

- 阶段 0 空白仓：无伪造空地图，`devstack rules check` 不误报。
- 阶段 1→2 成型仓：已具备真实目录树与模块地图，`devstack arch check` 退出码 `0`（零失效路径），代码仓 `devstack env check` 退出码 `0`。
- 阶段 2 改动后：新增/修改的模块、命令、MCP 工具与规则均在对应地图中有准确条目，重新调 `memory_context` 与 `peek` 可直接命中。

## 失败

- 空白仓强行塞入一堆空的占位目录或假模块：删除占位项，退回阶段 0 最小骨架。
- 项目已经长出多个目录却迟迟没建地图：按阶段 1 立即补建第一版真实地图，或在 `anomalies` 明确提示派发方立项补建。
- 地图路径已失效或指向旧布局：立即对照当前真实目录修正（`P-165`）。

