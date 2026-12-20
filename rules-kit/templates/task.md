---
id: T-0000
title: 一句话说明要做什么（动词开头）
module: platform
server_task: ""
status: ready
priority: P2
owner: ""
assignee: ""
lease_until: ""
depends_on: []
scope: []
verify: ["<按 knowledge/ENVIRONMENTS.md 填写本项目验证命令>"]
artifacts: []
base_commit: ""
end_commit: ""
verify_failures: 0
created_at: "2026-01-01T00:00:00+08:00"
updated_at: "2026-01-01T00:00:00+08:00"
created_by: lead
blocked_reason: ""
blocked_kind: ""
reviewer: ""
---

# T-0000 标题

> 本文件是**格式参考**。实际任务通过 MCP `dispatch_task` / `track` 或 `devstack call task.create` 生成，避免手写出错。
> 规则：frontmatter 值只能单行；数组用 JSON；长文本写进正文。

## 背景 Context

为什么做这件事：现状、痛点、相关链接（issue/ADR/规格）。

## 目标 Goal

可验证的一句话目标。不要写“优化一下”这种无法验收的目标。

## 计划 Plan

1. 先做什么
2. 再做什么
3.（建议 3-7 步；执行中可调整，但调整要写进进度）

## 验收标准 Acceptance

- [ ] A1 可执行、可观察的判据（例：测试命令通过）
- [ ] A2 代码/文档位置明确（写具体路径）
- [ ] A3 没有回归（例：现有测试全绿）

## 进度 Progress

- 由执行端 `report` 工具或服务端任务进度接口自动追加，不要手工整理成流水账。

## 验证 Verification

- 由 `devstack bridge` 在收尾门禁中执行并回写结果，完整输出可通过 MCP `command(action="output")` 或任务详情查看。

## 交付物 Artifacts

- 产物路径（截图、导出文件、构建包），没有就写“无”。

## 踩坑 Pitfalls

- 本次踩到的坑与已记录的 P-xxx 编号；没有就写“无”。

## 备注 Notes

- 给下一个 agent 的额外上下文、未决问题、需要人类决定的事项。
