---
name: curator-conflicts
description: 整理者任务的说明里有“冲突”一节、派发方审这个任务时用（整理记忆、偏好、文档）：逐条核实双方出处，误报写进 review(action="record")，真冲突交所有者定。
---

# Skill: curator-conflicts

## 步骤
1. 先跑 `review(action="brief")` 取审查等级和简报：远程 MCP 调只读 `review(action="brief", id=...)`（`id` 必填、`workspace` 可选），本地跑 `devstack audit-brief <任务>`。低 → 不派审查员，派发方核对改动范围后记 `review(action="record")`；中 / 高 → 按 `independent-review` 派审查员；`review(action="record")` 必填 `id`、`verdict`、完整 40 位 `head_sha`，误报说明写 `notes`。
2. 读说明里的“冲突”一节，把每条冲突列出来。
3. 逐条核实双方出处：通用偏好用 `devstack call prefs.get` 或读 `rules-kit/preferences.md` 看原文；项目偏好、约束、踩坑按编号查原文件。
   - 执行端简报不带派发方专用偏好：简报里找不到不等于没有，去 `knowledge/PREFERENCES.md` 查。
4. 两边其实是同一件事的误报：写进 `review(action="record")` 说明，不打扰所有者。
5. 真冲突逐条 `owner(action="notify")`：写 A、B 两段原文和出处（文件 / 编号 / 版本），指出哪边是所有者此前的决定，请他定。
6. 所有者定了再派任务改文件；定之前不动原件。

## 判据
- 每条冲突都有两边的原文和出处，不靠记忆或转述。
- 误报不进所有者通知；真冲突一条一个通知，能直接选。
- 改文件的任务在所有者定之后才派。

## 失败
- 查不到出处：写“未找到”，不判成真冲突，也不删那条。
- 两边都是所有者决定、时间不同：按日期取新的，同时把旧那条写进通知。
- 所有者不定：挂着不派，任务记 blocked。
