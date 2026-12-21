# 记忆维护：踩坑、整理、巡检与回流

长期记忆分工见 `PROTOCOL.md`「讨论、命令任务与定时记忆」；通用命令速查见 `rules-kit/base/commands.md`。

## 一、核心记忆文件分工（项目私有，升级永不覆盖）

| 文件 | 存什么 | 维护方式 |
| --- | --- | --- |
| `ARCHITECTURE.md` + `architecture.json` | 方向、不变量、代码目录地图、跨边界数据流与模块场景图 | 改结构同任务同步；`devstack arch check` 校验 |
| `CONSTRAINTS.md` | 本项目私有硬约束（`PC-xxx`） | 所有者确认后写入；通用条通过 `devstack rules promote` 回流 |
| `REVIEW.md` | 本项目主分支审查致命红线与冒烟清单 | 仅放主分支；改动强制升为高审 |
| `knowledge/PREFERENCES.md` | 本项目协作偏好与纠正 | 派发方经所有者确认后更新 |
| `knowledge/PITFALLS.md` | 本项目踩坑库（`P-xxx`，同一现象第二次必记） | 经 `devstack pitfall` 增改退役 |
| `knowledge/DURABLE.md` | 长期结论与待确认台账 | 整理者与派发方共同维护 |
| `knowledge/ENVIRONMENTS.md` | 本地依赖、构建/测试与静态检查命令登记 | 首次接入登记，`devstack env check` 校验 |

## 二、踩坑库维护（`devstack pitfall`）

```bash
# 按模块或标签查询生效踩坑（加 --all 含已退役条目）
devstack pitfall list [--dir .] [--module <路径>] [--tag <标签>] [--json]

# 查看单条完整内容
devstack pitfall show <P-NNN> [--dir .]

# 新增踩坑（外部环境类加 --external）
devstack pitfall add --title "<标题>" --module "<模块>" --tags "<逗号标签>" \
  --symptom "<现象>" --cause "<根因>" --fix "<修法与护栏>" [--external]

# 复核更新状态或备注（自动刷新 updated 日期）
devstack pitfall update <P-NNN> [--status "<状态>"] [--note "<复核说明>"]

# 有代码/单测/门禁证据兜住或流程已废止时退役
devstack pitfall retire <P-NNN> --reason "<文件:函数或测试名>"

# 到期复核门禁（无到期退出 0，有到期退出 1）
devstack pitfall due repo [--days 90] [--json]
devstack pitfall due external [--days 90] [--json]
```

- 跨项目通用的好规则或踩坑，用 `devstack rules promote <仓库路径> <ID> --to coding --kit-repo 0xlinwen/devstack-kits` 自动脱敏提 PR 回流模板库。

## 三、定期记忆整理与巡检（定时任务模板）

所有定期维护模板均位于 `rules-kit/docs/runbooks/*-schedule.json`，通过 `devstack call schedule --file <模板路径>`（JSON 内含 `"action": "create"`，需设置 `DEVSTACK_WORKSPACE` 或在参数中指定 `workspace`）创建，取消旧定时任务用 `devstack call schedule '{"action":"set","id":"SCH-…","status":"cancelled"}'`：

| 定期任务 | 模板文件 | `gate` 门禁命令 | 职责说明 |
| --- | --- | --- | --- |
| 每日记忆整理 | `curator-schedule.json` | `devstack memory due` | 读 `devstack memory digest`，更新踩坑、`DURABLE.md`、`architecture.json` 与已有合并证据的规划步骤；冲突与偏好/约束修改只记待确认建议 |
| 每晚仓内踩坑核对 | `pitfall-sweep-schedule.json` | `devstack pitfall due repo` | 对照源码/单测/门禁复核本仓踩坑，有确凿证据才 `retire`，仍成立的 `update` 刷新日期 |
| 每周外部踩坑核对 | `pitfall-sweep-external-schedule.json` | `devstack pitfall due external` | 只读核对本机/服务器外部环境类踩坑，严禁改配置或碰密钥，核过写 `update` |
| 每日代码库体检 | `health-schedule.json` | `devstack health due` | 只读统计代码/测试/文档增幅、防御写法增量、大文件与返工信号，全绿静默跳过 |
| 每周架构对账 | `arch-review-schedule.json` | `devstack arch due` | 只读核对 `architecture.json`、`ARCHITECTURE.md` 与源码一致性，发现漂移写入摘要交派发方处理 |

## 四、本地快速巡检与报告

```bash
# 查看知识库是否到期需要整理（退出 0 无需整理，1 需整理）
devstack memory due [--dir .] [--days 30] [--json]

# 输出当前知识库摘要（供整理者或人工复盘）
devstack memory digest [--dir .] [--json]

# 全工作区巡检（待审/卡住/未认领/超时/规划未勾）与进度汇报
devstack patrol [--workspace /acme/<repo>] [--stale-min 60] [--json]
devstack report [--workspace /acme/<repo>] [--since 24h] [--send]
```

## 五、历史记录与回滚

- 所有长期记忆文件均由 Git 版本管理，历史变更直接用标准 Git 命令查阅与恢复：

```bash
git log --oneline -- knowledge/ ARCHITECTURE.md CONSTRAINTS.md
git show <commit>:knowledge/PITFALLS.md
```

- 任务正文、进度、交接与审计历史以云端 `devstack server` 为准，通过 MCP `tasks(action="get")` / `tasks(action="list")` 或面板检索。
