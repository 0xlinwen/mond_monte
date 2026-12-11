# devloop — 辅助层与项目记忆

服务于代码仓库：任务、决策、偏好、踩坑、技能、文档。代码不依赖它构建，但它是项目历史：**随仓库提交并保留**
（`state/` 例外：本机缓存，只有 `state/project.json` 进 git）。方向、结构与不变量见 `ARCHITECTURE.md`。

## 接 devhub

桥按设备装在 `~/.devloop`，令牌在 `~/.config/devloop/device.env`，都不在仓库里：

```bash
~/.devloop/bin/devloop pair --url https://ws.lin-wen.com   # 面板配对码换两把令牌，写进 device.env
~/.devloop/bin/devloop add <仓库目录> --workspace <工作区>
```

安装与常驻见框架仓库的[设备桥 runbook](https://github.com/0xlinwen/devloop/blob/main/devloop/docs/runbooks/device-bridge.md)（设备专用，不随 kit 发布）。

## 记忆地图

会话开始、压缩后自动给一页目录地图；要一次拿全：MCP `memory_context` 或 `devloop/bin/hub memory-context --role dispatch|exec|discuss`。

| 想知道 | 看这里 |
| --- | --- |
| 项目是什么 | `state/project.json`、本文件 |
| 现在做到哪 | devhub 看板；本机缓存 `state/STATUS.md`、`state/tasks/` |
| 多任务工作的目标、步骤、已定的决定 | `plans/*.md`（可附同名 `.svg`） |
| 为什么这么做 | `docs/adr/`、任务交接 |
| 偏好 / 踩坑 / 环境 | `knowledge/PREFERENCES.md`、`knowledge/PITFALLS.md`、`knowledge/ENVIRONMENTS.md` |
| 讨论过什么 | `state/discussions/` |
| 可复用流程 | `skills/`（原件 `devloop/skills/`；装好后仓库根 `.agents/skills`、`.claude/skills` 自动有相对链接） |
| 全局架构图 | `architecture.json`（没有就按 `skills/architecture/SKILL.md` 生成；`devctl arch check` 校验） |
| 长期记忆的版本 | `docs/runbooks/memory-maintenance.md` |

## 组成

| 路径 | 内容 |
| --- | --- |
| `bin/devctl` | 转发入口：exec 设备上的桥程序 `~/.devloop/devloop/bin/devctl`；唯一状态写入口（任意目录可执行） |
| `bin/hub` | 转发入口：exec `~/.devloop/devloop/bin/hub`；派发方命令行、`hub mcp`、`hub track-check` 钩子（`hub progress-check` 不再安装，保留给旧安装） |
| `lib/`、`bin/merge-driver`、`bin/devloop` | 程序代码与合并驱动：只在设备 `~/.devloop/devloop/` 和框架源仓库里，项目仓库不装（分工见 `ARCHITECTURE.md`） |
| `device/` | 设备程序（只在框架仓库，发布到 `~/.devloop`）：`device/bin/devloop`、`device/bin/agent-runner.sh`、MCP 配置 `device/config/` |
| `ARCHITECTURE.md`、`CONSTRAINTS.md`、`PROTOCOL.md` | 方向与边界、红线、循环协议 |
| `plans/`、`architecture.json` | 规划、全局架构图数据（桥推给面板） |
| `knowledge/`、`skills/`、`docs/`、`templates/` | 偏好 / 踩坑 / 环境、可复用经验、ADR 与手册、模板 |
| `state/` | 本机缓存 |

项目仓库（面板新建、本地 `install.sh` 装的）里 `devloop/` 只有辅助层和 `bin/devctl`、`bin/hub` 两个转发入口，程序只有设备上的一份；
框架仓库（`0xlinwen/devloop`）里 `devloop/lib/`、`devloop/bin/` 照旧是完整代码，开发和测试方式不变。

## 一次开发

按 `PROTOCOL.md` 的循环；交互式 / 无人值守两种跑法见框架仓库的[本机跑一轮循环](https://github.com/0xlinwen/devloop/blob/main/devloop/docs/runbooks/run-the-loop.md)（设备专用，不随 kit 发布）。
