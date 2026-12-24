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

# 到期复核门禁（无到期退出 0，有到期退出 1；周期默认由命令内置，可按需传 --days N）
devstack pitfall due repo [--days N] [--json]
devstack pitfall due external [--days N] [--json]
```

- 跨项目通用的好规则或踩坑，用 `devstack rules promote <仓库路径> <ID> --to coding --kit-repo 0xlinwen/devstack-kits` 自动脱敏提 PR 回流模板库。

## 三、按需创建定时巡检（经所有者授权）

不再维护写死时间的定时模板文件；确需定期巡检时，先获所有者明确授权，再直接用 CLI `devstack schedule create --file <schedule.json>` 现建（`gate` 可指向 `devstack memory due` / `devstack pitfall due repo` / `devstack health due` / `devstack arch due`，全绿静默跳过）：

```json
{
  "action": "create",
  "workspace": "/acme/<repo>",
  "assignee": "dev-1",
  "title": "定期只读巡检",
  "cron": "0 4 * * 1",
  "tz": "+08:00",
  "gate": "devstack health due",
  "plan": ["执行只读巡检并汇报异常"],
  "acceptance": ["输出巡检摘要，不改代码"],
  "scope": [],
  "verify": ["git diff --quiet HEAD"]
}
```

取消或暂停定时任务：`devstack schedule pause <SCH-…>` / `devstack schedule cancel <SCH-…>`（或在面板「定时」页签操作）。

## 四、本地快速巡检与报告

```bash
# 查看知识库是否到期需要整理（退出 0 无需整理，1 需整理）
devstack memory due [--dir .] [--days N] [--json]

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
