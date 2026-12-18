---
name: devctl-loop
description: 在本仓库做任何开发（领任务、改代码、按调用链跑测试、收尾）时用，按精简模式或人工收尾走完一轮。
---

# Skill: devctl-loop

**前提**：`devloop/bin/devctl` 可用；读 `AGENTS.md`。

## 默认：精简模式（桥起的执行者）
1. `devctl task next --agent <你> --claim`；读 `brief`。
2. 改代码，跑简报里的验证命令（测试按调用链跑：改动模块 + 依赖它的模块；全量由派发方合并前跑；测试要精简、要快，测行为不测实现细节）；每做完一个计划步骤在同轮顺手调 `report(step=k)` 及时更新面板进度（必填，只写「[k/N] 完成：步标题」，不发讨论留言/不叫醒派发方）。连续报错或方案拿不准时可用 `ask_advisor(question)`：仅这种情况用、每任务限 2 次、严禁绕过工具直接用 shell 调 `agy`；越界或要改架构仍走 `--blocked`。
3. `devctl lean done "<说明>"`：说明写改了什么、跑过的验证，够审查的人判断就停；它提交改动、写 summary，其余收尾见 C-003。

## 人工收尾（没有程序收尾时）
1. `devctl status`；无任务就停。
2. `devctl task next --agent <你> --claim`；读 `brief`。
3. 每做完一步记进度：`devctl task note <id> --message "做了什么/结果/下一步"`。
4. `devctl task verify <id>`。
5. `git fetch origin && git merge origin/main`，有冲突就解决并重跑验证。
6. `devctl task accept <id> A1…`；`devctl task handoff <id> --from <文件>`；`devctl task done <id>`。

## 判据
- 默认模式看简报里的验收和验证命令；人工收尾过 `devloop/PROTOCOL.md`「门禁（done）」。
- `devctl check` 0 错误（记账类警告按提示补）。

## 失败
- 卡住：`devctl lean done "<说明>" --blocked "原因"`；人工收尾用 `devctl task status <id> --status blocked --reason "原因" [--kind input|failed]`，不要猜。
- 验证失败：修完重跑；默认模式不要自己跑收尾。
