---
name: map-and-checkpoints
description: 按项目成长阶段主动构建、查阅与更新本项目架构地图（ARCHITECTURE.md / CONTEXT.md + architecture.json）并配套自动化检查点时使用；空白期不硬造空壳，成型期主动建图，演进期先查后改、改完同更防漂移。
---

# 地图按阶段生长与检查点闭环（B-005）

## 阶段判定
- **阶段 0 · 空白起步期**（业务目录 < 3 且业务文件 < 10）：不硬造空目录树或假 `architecture.json`，只在 `ARCHITECTURE.md`（或 `CONTEXT.md`）写清目标与不做什么。
- **阶段 1 · 成型触发期**（满足任一：业务目录 ≥ 3、业务文件 ≥ 10、开始 `C-016` 多任务拆分、或找代码需翻超过 2 次目录）：AI 主动构建第一版模块目录与调用链地图，不等所有者提醒；`memory_context` 与 `devstack rules check` 越过阈值也会提醒。
- **阶段 2 · 演进维护期**（已有地图）：严格执行「先查 → 同更 → 过检查点」。

## 步骤
1. **动手前先查双地图，不盲搜、不猜命令**
   - 派发方 / 远程 AI：先调 `memory_context(workspace)` 拿到套件开关、静态检查、模块目录（`modules`）与核心调用链（`flows`，含 `路径 符号`），再顺着入口用 `peek(workspace, items=[...])` 或 `peek(workspace, grep=..., path=...)` 精准读源码。
   - 本机 / 执行端 AI：先跑 `devstack arch map [关键词]` / `devstack arch flow [关键词]`，或查 `rules-kit/base/commands.md`、`ARCHITECTURE.md`。
2. **阶段 1 主动建第一版地图**
   - 在 `ARCHITECTURE.md`（或 `CONTEXT.md`）写清目录定位表与高频改动入口。
   - 代码仓同步建 `architecture.json`（含 `layers`、`modules`、`edges` 与主要 `flows`，每步 `code` 写精确 `路径 符号`），跑 `devstack arch check --strict` 确认零失效路径、零死符号、零重叠、零未归属核心文件。
   - 顺手跑 `devstack env check` 在 `knowledge/ENVIRONMENTS.md` 登记静态检查命令，按需在 `.devstack.json` 配单仓 `extra_checks` / `protected_paths`。
3. **阶段 2 演进期同任务同步与固化检查点**
   - 新增/改名/删除业务模块、目录归属或跨模块调用链 → 同任务同步 `ARCHITECTURE.md`（或 `CONTEXT.md`）+ `architecture.json` 并过 `devstack arch check --strict`。
   - 新增/修改约束、红线、检查点或脚本路径 → 同任务更新文档引用并过 `devstack rules check .`；重复复发的问题沉淀为 `.devstack.json` `extra_checks` 或自动化测试，并按 `C-021` 完成 1 负 + 1 正实效核验（跨项目通用能力经 `devstack rules promote` 回流）。

## 判据
- 阶段 0 无伪造空地图，`devstack rules check` 不误报。
- 阶段 1→2 具备真实模块与调用链地图，`devstack arch check --strict`、`devstack rules check .` 与 `devstack env check` 退出码均为 `0`。
- 改动后重新调 `memory_context` / `devstack arch flow` 可一步精准命中新入口。

## 失败处理
- 空白仓硬塞占位空模块：删除占位项退回阶段 0 骨架。
- 项目已成型却缺地图：按阶段 1 补建或在 `anomalies` 提示派发方立项。
- 地图路径或符号失效：立即对照当前真实源码目录修正，禁止沿用过时布局。
