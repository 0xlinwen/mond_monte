# 派发方手册：用 `devstack mcp` 与 CLI 派单、盯进度、审查合并

`devstack mcp` 提供统一的派发 / 讨论 / 执行端 MCP 服务（本地 stdio 或远端 `--http`），复用同一套权限隔离、必填校验、两步签名与实时只读镜像能力。完整工具表与参数见 `rules-kit/base/commands.md`；签名与信任名单见 `PROTOCOL.md`。

## 一、连接与环境变量

- **环境变量优先**（无显式参数时依次读取）：`DEVSTACK_URL`、`DEVSTACK_TOKEN`、`DEVSTACK_WORKSPACE`、`DEVSTACK_SIGNING_KEY_FILE` / `DEVSTACK_SIGNING_KEY`、`DEVSTACK_OPS_WORKSPACE`、`DEVSTACK_REPOS`。
- **默认配置目录**：`~/.config/devstack/`（`0600` 权限，含 `dispatch.env` / `device.env`、`bridge.json`、`trusted/`、`signing/`）。
- **工作区自动解析**：命令行或工具未显式传 `workspace` 时，依次取 `DEVSTACK_WORKSPACE`、`.devstack.json` 中的 `workspace`。

## 二、通知与浏览器设备登记

### 飞书 / Lark 通知
- **账号级通知**：在面板「设置 → 通知」配置 Webhook，服务端 `owner.notify`（MCP `owner(action="notify")`、`devstack report --send`）通过该通道推送。
- **执行端直发通知**：通过 MCP `remote_config`（`action=lark_webhook`）发送签名指令写入执行端配置，用于设备登记确认链接与安全告警。

### 浏览器签名设备登记（一键流程）
1. 在面板「设置 → 本浏览器」点击「一键启用并发送授权」：浏览器本地生成 RSA-2048 密钥对、调用 `device.register` 上传公钥，并自动发送 `【申请登记】<设备名>`；
2. 点击 Lark 收到的确认链接完成授权（或由本机执行 `devstack trust device <设备名>` / 派发方调 MCP `remote_config` `action=trust_device` 写入 `~/.config/devstack/trusted/`）；
3. 撤销设备信任用 `devstack trust remove <设备名>` 或 `remote_config` `action=untrust_device`。

## 三、远程 HTTP 模式与命令行直调

### 远程 HTTP MCP（`devstack mcp --http`）
- 云端会话连接 `https://ws.lin-wen.com/mcp`（反向代理到服务端 `devstack mcp --http 127.0.0.1:8770 --url http://127.0.0.1:8866`）。
- 每个请求带 `Authorization: Bearer <token>`，按令牌角色开放对应工具集（`dispatch` 全量 17 工具、`view`/`audit` 12 只读工具、`exec` 4 工具）。
- 服务端未启用代签时，写工具自动走两步签名（见技能 `rules-kit/skills/remote-sign/SKILL.md`）。
- 远程 `ship` 会向服务端 `whoami.repo_host_workspace`（可通过 `DEVSTACK_OPS_WORKSPACE` 指定）的运维话题发送签名 `【合并任务】`，由 `devstack repohost` 校验分支头一致、无冲突后以 merge commit 合并并返回 `【合并任务·回执】`。

### 命令行调用（`devstack call`）
当会话未加载 MCP 或需批量派单时，直接用 `devstack call`（与 `devstack mcp` 共用同一套校验、签名与工具实现）：

```bash
devstack call --list                                           # 列出当前身份可用工具
devstack call tasks '{"action":"pending","workspace":"/acme/my-repo"}'  # 单次调用 MCP 工具
devstack call dispatch_task --file task.json                   # 从 JSON 文件派单
devstack call --batch tasks.json --parallel --concurrency 6    # 批量并行调用
devstack call task.board '{"workspace": "/acme/my-repo"}'      # 带点号直调服务端 RPC
```

## 四、派单规格要求（`dispatch_task` / `command(action="run")`）

- **必填项**：`dispatch_task` 必须提供 `title`、`plan`、`acceptance`、`scope`、`verify`；`command(action="run")`（不起模型、直跑白名单命令）必填 `assignee`、`title`、`verify`（可选 `cmd_timeout` 与 `wait`）。
- **定位与验证**：
  - 派前先调 `memory_context` 与 `peek`（或本地 `devstack arch map` + `git grep`）定位真实代码，`plan` 首条写明「已查过：在 `文件` `函数`（行号）…」或「未查：在 `目录` 里查…」，并注明「测试：N 档」。
  - 改代码任务的 `verify` 首条应运行 `knowledge/ENVIRONMENTS.md` 登记的静态检查与相关测试；只读/调研任务 `verify` 用 `git diff --quiet HEAD` 并设 `auto_close: true`。
  - 修改模块目录或架构引用函数时，将 `architecture.json` 纳入 `scope` 以通过 `devstack arch check`。
- **大小与规划门禁**：单任务代码文件达到 `large_code_files`（默认 4）或验收超过 3 条时须拆任务或提供 `split_reason`；大块工作先写规划 `plans/<名字>.md` 并关联 `plan_step`。
- **改派与打断**：任务派出后需调整范围或需求，先调 `task_manage(action="amend")` 重签更新字段，再按需调 `message(action="post", interrupt=true)` 打断执行者带新要求续跑；取消任务前须先检查下游 `depends_on`。
- **命令输出读取**：`command(action="run")` 完整输出（≤1MB）用 MCP `command(action="output")` 分页读取（`id`、`index`、`offset`、`limit`）。

## 五、环境、静态检查与审查红线

- 新代码库首次接入先运行 `devstack env check`，确认本机依赖与静态检查工具已安装并登记在 `knowledge/ENVIRONMENTS.md`；缺失工具时当轮通过 `owner(action="notify")` + `owner(action="ask")` 告知所有者，安装核实前不派改代码任务。
- 项目主分支可维护 `REVIEW.md`（致命红线 + 冒烟验证步骤）；`review(action="brief")` 会强制读取主分支版本拼入审查简报，且任何修改 `REVIEW.md` 的分支会自动升为高审（`review_level=high`）。

## 六、盯进度、巡检与汇报

- **实时事件监听（首选）**：有本机 shell 时一律使用单条长连接 `devstack watch --workspace /acme/<repo> --alerts`（或按单任务 `--task <ID>`、`--once`、`--timeout 600`）；纯远程无 shell 会话使用 MCP `wait_event` 短等（≤30 秒，传 `cursor` + `skip`），严禁用 `schedule` 定时轮询替代 WS 等待，禁止高频轮询 `tasks(action="pending")` / `tasks(action="get")`。
- **全区巡检**：`devstack patrol [--workspace /acme/<repo>] [--stale-min 60] [--json]` 一键检查待审积压、卡住、无人认领、超时任务与未勾规划（退出码 0 正常、1 有待处理项、2 连接失败）。
- **进度汇报**：`devstack report [--workspace /acme/<repo>] [--since 24h] [--send]` 生成时间窗口内的合并/在途/卡点摘要（`--send` 通过 Lark 推送）。
- **在途总览**：`devstack wip [--fetch] [--json]` 查看本地分支、worktree、未提交改动与 `audit_gap` 状态。

## 七、独立审查与合并关闭

1. **生成简报**：派审查前运行 `devstack audit-brief <任务ID> [--base main] [--ref HEAD]` 或 MCP `review(action="brief")` 获取审查等级（低 / 中 / 高）与标准简报（含主分支 `REVIEW.md` 红线）。
2. **记录审计**：审查通过或退回后调 MCP `review(action="record")`（必填 `id`、`verdict`、完整 40 位 `head_sha`；退回时 `notes` 开头标原因标签 `[漏调用方]` / `[测试未跑]` / `[做法不当]` / `[需求变更]` / `[规格不清]`）。
3. **合并与关单**：
   - 本地合并：`devstack ship --ready` 查候选 → `devstack ship <任务ID>` 或 `devstack ship --batch A,B,C --test-cmd "<全量测试命令>"`；
   - 已合关单：`devstack ship --merged A=<sha>,B=<sha>` 或 MCP `task_manage(action="close")`（附 `merge_commit` 与 `plan_step`）。

## 八、随记、交接与讨论记录

- **随记（`note`）**：所有者说“记一下 / 回头看”时用 MCP `note`（`action=create/update/get/board/list/books/book_create`）记录账号级随记（支持 `目录/*` 按本子目录筛选），不与 `track` 任务混用。
- **派发方交接（`handoff`）**：长任务或压缩前用 `devstack handoff append --workspace /acme/<repo> --file handoff.md`（或 MCP `note` `action=handoff_append`）追加到云端随记，跨会话不丢。
- **讨论记录（`discussion`）**：方案定案后用 MCP `discussion`（`action=create/update/get/list/archive/delete`）沉淀问题、结论、定下的、未定项及关联任务/规划。

## 九、新设备与本地派发方一次性初始化

```bash
# 1. 生成派发方 RSA-2048 密钥对（私钥保存至 0600 目录）
devstack keygen --name mac --out ~/.config/devstack/signing

# 2. 服务端签发令牌（在 62 服务器执行）
devstack token issue --data /opt/devstack/data --agent mac --roles dispatch,audit --workspaces '/acme/*'

# 3. 执行端将派发方公钥加入本地信任名单
devstack trust add ~/.config/devstack/signing/mac.pub.pem --workspaces '/acme/*' --allow task,message,audit,schedule

# 4. 或用面板一次性配对码快速接入新执行设备
devstack pair --url https://ws.lin-wen.com --code <配对码>
```
