# 派发方：用 MCP 派任务、审计

`devloop/bin/hub mcp` 是本地 MCP 服务（stdio）：AI 在哪台机器就跑在哪台，连服务器上的 devhub。编号、必填检查、签名都由它做；执行端和讨论也用这个 MCP，按身份给工具。签名、信任名单、协议版本见 `PROTOCOL.md`“签名与信任名单”。

## 配置

- Claude Code 用仓库根的 `.mcp.json`，Codex 用 `~/.codex/config.toml`（写法见框架仓库的[设备桥](https://github.com/0xlinwen/devloop/blob/main/devloop/docs/runbooks/device-bridge.md)“MCP 接入”）。
- 连接读 `DEVHUB_URL`、`DEVHUB_TOKEN`，没有再读 `~/.config/devloop/dispatch.env`（0600，环境变量优先）。
- 任务签 v2（含指派对象和整数 `proto`）；带 `cmd_timeout` 的命令任务签 5，带 `agent` 的签 4，只带 `model` 的签 3；桥比任务旧时先自更新，心跳报 `[桥协议] N`；派发时不再提示旧桥，看心跳的 `[桥协议] N` 判断（旧桥的任务会等它自更新后开工）。
- 工作区：`pending` 不填只看本会话范围；其他工具依次用 `DEVLOOP_WORKSPACE`、`DEVHUB_WORKSPACE`、`devloop/state/project.json` 的 `workspace`，都没有报错。

## Lark 地址（两个目标，不通用）

- 账号级：`hub notify set` 写 devhub（面板「设置」也是这一份），服务端 `owner.notify` 用它转发；`hub notify get` 看配置状态，不显示地址。
- 执行端直发：`remote_config` 的 `action=lark_webhook` 给执行端桥发签名指令，桥写 `device.env` 的 `DEVLOOP_LARK_WEBHOOK`；登记授权链接、新任务、冒用告警由桥直接发。

两个地址互不影响：设一个不会改另一个；按“谁发这条通知”选。`hub notify send` 和 MCP `notify_owner` 是同一份实现（都走服务端 `owner.notify`）。

## 设备登记：一条流程，三个入口

网页聊天设备从上传公钥到本机认它，是一条流程的三步，三个入口各写一处、目标不同：

1. `hub device register --name <设备名> --pem-file <公钥>`（面板「本设备」上传走同一个 `device.register`）——把 RSA-2048 公钥登记到 devhub 账号级，只说明“有这台设备”，本机还不信任。
2. `hub trust device <设备名>`（在那台要接受它的 Mac 上）——从 devhub 取公钥、本地重算指纹、和面板核对后写本机信任名单 `~/.config/devloop/trusted/`（任务线和沟通线都认）。
3. `remote_config` 的 `action=trust_device`（人不在 Mac 前，派发方远程做第 2 步）——签名 `device` 指令发给任务线的桥，桥验签后写同一份本机信任名单；`name` 用设备名，`fingerprint` 用面板显示的值，`perm` 选 `chat` / `task`。

第 1 步必须先做；第 2、3 步目标相同（本机信任名单），选一个就行。删除用 `hub trust remove` 或 `remote_config` 的 `action=untrust_device`。

## 远程模式（`hub mcp --http`）

云端会话直接连 `https://ws.lin-wen.com/mcp`（nginx 转到服务器上的 `hub mcp --http --listen 127.0.0.1:8770`，只听本机）。每个请求带 `Authorization: Bearer <devhub 令牌>`，按令牌角色给工具：dispatch 全套；view / audit 只读（`tools.py` 的 `READ_ONLY_TOOL_NAMES`）；其它（含 dev）为空并拒绝调用。服务器不存令牌、私钥和草稿；令牌只用于这一次请求。`memory_context` 没有本地仓库：读 devhub 上的项目文件，不读本机仓库和本机规划，读不到会说明。

服务器代签（62 的 `devloop-mcp` 设了 `DEVLOOP_SERVER_SIGNING=1` 和 `DEVLOOP_SIGNING_KEY_FILE`）：写工具直接调用，一次完成，用服务器的 `ws-mcp` 钥匙签；新派发设备只要令牌。dev-1 和 repo-host 的信任名单里登记一次 `ws-mcp`（allow 含 merge）即可。没开代签时才走下面的两步签名。

写工具两步签名（没开代签时）：见技能 `remote-sign`。

远程 `ship` 不跑本机 git：签一条【合并任务】发到 `/acme/devloop` 的运维话题（令牌要有这个工作区的访问权），由 repo-host 合并。参数 `id`、`workspace`；`commit`（完整 40 位，默认取最新独立审计的 head）和 `repo`（默认 `0xlinwen/<项目名>`）可选；`batch` / `ready` / `merged` / `pr` 只在本机跑。第二步返回 `thread`、`result`（已发合并指令，等回执）和 `receipt`；回执看该运维话题：`【合并任务·回执】<任务号> ok <合并提交号>` 或 `fail <原因>`（面板或 `message.list`）。前提：repo-host 的信任名单给这把派发方钥匙 `allow` 含 `merge`。远程服务不改本机仓库和状态；`set_scope` 拒绝（每次调用带 `workspace`）；`close_task` / `track` 只改 devhub，规划勾步在本机做；`audit` 的 `head_sha` 只收完整 40 位。

## 命令行调用

云端会话的进程在环境 setup 脚本之前就启动，MCP 常常加载不上；这时用 `hub call`：同一份工具实现（进程内调 `hub mcp` 的 `tools/call`），身份、签名、令牌读取和 `hub mcp` 一样。

```bash
devloop/bin/hub call --list                                  # 当前身份可用的工具名和一句说明
devloop/bin/hub call pending '{"workspace": "/acme/repo"}'   # 参数是 JSON 对象
devloop/bin/hub call dispatch_task --file task.json          # 参数多时写文件
devloop/bin/hub call --batch tasks.json                      # [[工具, 参数], ...]，按顺序调
```

`task.json` 就是 `dispatch_task` 的参数对象（`assignee`、`title`、`plan`、`acceptance`、`scope`、`verify` 等，字段见下面“工具”表）。输出每个工具一段：先一行 `--- <序号> OK|ERR <工具>`，再是工具返回的文本；`--json` 改输出 JSON 数组。任何一次返回错误退出 1，参数不是合法 JSON 退出 2。

`hub audit` 和 `hub pending` 也走同一份：audit 的 `head_sha` 必填、`verdict` 只收 approved / changes_requested；pending 输出 MCP pending 的同一批条目（含补报异常），没有事项退出码 3。

`hub create` 命令行派任务也走这个 `dispatch_task`（同样的规格行、scope 点名、大小、设计敏感路径检查）；`hub update --status done` / `--status cancelled` 分别走 `close_task` / `cancel_task` 的门禁（要 `--merge-commit` / `--reason`），不再直接改状态。

`--batch` 中途出错不中断：后面的照常调，最后退出码 1（第 1 段就 ERR 也一样）。前后有依赖的调用要拆成单独命令，别塞进一个 `--batch`（比如先派任务再审计：派任务失败时审计没有任务号可审，照调也只会多报一个错）。

## 一个项目一个派发方会话

每个会话一份环境，只看自己管的项目：

```bash
export DEVLOOP_WORKSPACE=/acme/tools/x     # 本会话默认工作区
export DEVLOOP_WORKSPACES=/acme/tools/*    # 可选默认范围，逗号分隔；不设 = 全部
```

`DEVLOOP_WORKSPACES` 收项目路径或目录模式（`/acme/tools/*` = 目录和下面，`*` = 全部）；默认工作区不在范围里报配置错误。临时改范围用 `set_scope`（存本机、不联网；优先级 `set_scope` > `DEVLOOP_WORKSPACES` > 全部）。同一身份开多个会话：各用不同的 `DEVLOOP_WORKSPACE` 和 state 目录。

## 工具

工具说明（tools/list）只留一句；参数细节和默认值看这里，参数名写错会提示最接近的正确名。

| 工具 | 做什么 / 非自明参数 |
| --- | --- |
| `pending` | 送审、卡住（`kind`）、久没动静（`why: quiet` 带 minutes，只报）、待回复，以及补报的异常（如 `closeout_stuck` 已结束未收尾、`unclaimed` 待开始没人领）；不填 `workspace` 列本会话范围。 |
| `wait_event` | 只读：阻塞等待新待处理项（送审、卡住、待回复、讨论），收到推送立即返回；`seconds` 默认 30、范围 1–120，`skip` 忽略已有项（任务号 / 讨论编号）；返回 `workspace`、`items`、`count`、`timed_out`（超时为 true）、`untrusted_content: true`。只读令牌可调。仅用于无 shell 的纯远程 MCP 客户端或单次 ≤30 秒短等；有本机 shell 一律后台挂 `hub watch`，禁止循环调它或设高频 schedule。 |
| `set_scope` | 改本会话范围：`workspaces: ["/acme/a"]`，`["*"]` 恢复全部；不填返回当前范围。 |
| `list_tasks` / `get_task` | 列表（可按状态筛）/ 详情（状态、进度、审计、送审分支和提交号、门禁）；送审任务另给 `changes`（`files`、`out_of_scope`、`removed_tests`）。 |
| `dispatch_task` | 派任务：`title`、`plan`、`acceptance`、`scope`、`verify` 必填、自动签名；`assignee` 不填用项目默认设备；参数见下。 |
| `run_command` | 命令任务（不起模型）：`assignee`、`title`、`verify` 必填，命令逐条写 `verify`，不写 `plan`；`cmd_timeout` 每条上限（1–3600 秒，签进签名）、`wait` 等结果（0–120 秒）；见下“命令任务”。 |
| `command_output` | 命令任务的完整输出：`id` 必填；不给 `index` 列各条大小，给了取一段：`offset` 从第几字节起（≥0，省略 = 末尾往前）、`limit` 字节数（默认 64KB、最大 256KB），返回 `next_offset` 可翻页；见下“命令任务”。 |
| `install_secret` | 远程配置令牌：`assignee`、`name` 必填，在任务线程发签名留言（正文即内容）；桥写进执行端 `~/.config/devloop/task-secrets/<名字>`，不建克隆（见设备桥“任务只读令牌”）。 |
| `amend_task` | 改已派任务的已签字段（`plan`、`acceptance`、`scope`、`verify`、`title`、`summary`、`assignee` = 改派），可同时带 `status`（`ready` / `in_progress` / `blocked` / `review`）：整份重签，执行端验签后按新内容继续（见框架仓库的[改已派任务](https://github.com/0xlinwen/devloop/blob/main/devloop/docs/specs/改已派任务.md)）。 |
| `run_review` | 给送审任务开独立审查（原执行者新会话、只读、免审），结论发回任务线程只作参考；`branch`/`commit` 换分支，自记任务写 `reviewer`。 |
| `audit` | 记审计 `approved` / `changes_requested`（带 `head_sha`），结论自动记进度；返工意见点名的文件不在 scope 时返回 `warning`，提示用 `amend_task` 加进 scope（只警告，审计照常记）。意见里只写文件名（如 `runner.py`）也算点名：scope 里没有一项以 `/<文件名>` 结尾或等于它就警告。 |
| `close_task` | 带合并提交号置 done；没有 approved 审计会被拒；`plan_step` 顺带勾规划步骤。 |
| `ship` | 合并流水线（同 `devctl ship`），见下“合并”；`json` 给全文，`batch` 一起合，`ready` + `limit` 自动选。 |
| `cancel_task` | 取消未结束任务（`id`、`reason` 必填）：最终决定，桥停执行者、先把未提交改动导出 `artifacts/<号>/uncommitted.patch`、没推送的提交导出 `unpushed-*.patch`，再删本地克隆和分支；导不出才保留副本。 |
| `post_message` | 在任务（`task`）或讨论线程（`thread`）发签名留言，`wake` 不填时任务线程叫醒；运行中的任务默认不打断（记进度，由执行端跑一轮只读讨论回答），`interrupt=true` 才打断执行者；外部原因修好后发一条签名叫醒即可恢复；未签名只记进度。 |
| `read_messages` | 只读：按任务（`task`）或话题（`thread`）读完整留言历史，二选一；`since` 默认 0、`limit` 默认 50（最大 200）；返回 `messages`、`count`、`untrusted_content: true`。只读令牌可调。 |
| `audit_brief` | 只读：取任务标准审查等级与审查简报 `markdown`（`id` 必填、`workspace` 可选）；返回 `review_level`、`changed_files`、`scope`、`acceptance`、`verify` 等。远程可用，不依赖本地 git。只读令牌可调。 |
| `reset_branch` | 重置分支：`id` 必填，在任务线程发签名的【重置分支】指令；桥先推备份标签 `backup/dev-…-<sha12>` 再删远端 `dev/<任务号>`（只删这一个分支，备份标签推不上去就不删）。信任名单里派发方 `allow` 含 `branch` 才认（缺省不含）；回执 `【重置分支·回执】` 在同一线程。 |
| `notify_owner` | 给所有者发 Lark 通知（`text` ≤1000 字，不挡工作）；没配地址返回 `sent: false`。 |
| `ask_owner` | 待所有者定：记一条待定项，`question`、`recommend`、`deadline`（YYYY-MM-DD）、`category` 必填，`options` 可省；`category` = 普通 / 设计 / 部署 / 密钥 / 生产配置 / 删数据。 |
| `decisions` | 待你定：`action=list` 列出待定项（含过期）；`action=notify` 发一条通知。 |
| `track` | 把派发方自己做的事记在面板上（自记任务），见下“track”。 |
| `track_done` | 自记任务收尾（`id` 必填）：`note`、`merge_commit`、`pr_url`、收尾四项可省；收尾四项（`docs` / `pitfalls` / `rules` / `plan_step`）`track_done` 与 `close_task` 都能填，省略时按任务推断（四项与门禁见 `docs/runbooks/closeout-gates.md`）。 |
| `note` | 账号级随记：`action` = create / update / get / board / list / books / book_create / handoff_append；见下“随记”“派发方交接”。 |
| `schedule_create` / `schedule` | 建定时任务（`every` 或 `cron` 二选一）/ `action=list`、`action=set`（要 `id`、`status`：active / paused / cancelled）。 |
| `discussion` | 讨论记录：`action=create` / `update` / `get` / `list` / `archive` / `delete`；`list` 可过滤 `task`（任务号）、`q`（关键词）、`archived`（true 只看归档 / false 只看未归档）、`limit`，见下“讨论记录”。 |
| `memory_context` | 完整记忆包（按需）：手上的工作、硬约束、偏好全文、安全红线、相关踩坑、进行中的规划、最近讨论。 |
| `remote_config` | `action=trust_device`（`name` + 面板“本设备”的 `fingerprint`，`perm`：chat / task）、`untrust_device`（`name`）、`lark_webhook`（`url`）、`trust_dispatcher`（`name` + `public_key` 公钥 PEM，`allow` / `workspaces` 可省）；`executor` 指定任务线执行者（不填 = 工作区里唯一在线的 dev，四个 action 都收）；细节见设备桥“网页聊天：登记设备”。 |

`dispatch_task` 的非自明参数：

- `summary` 背景；`priority` P0–P3（默认 P2）；`depends_on` 依赖的任务号。
- `avoid` 明确不要做的事（简报单列“不要做 / 边界”）；`retest` 上线后实测步骤（每条一句，签进任务）。
- `min_kit` 执行端 kit 至少到这个提交才领（7–40 位提交号）：改了 devloop 框架、紧接着派依赖新框架的任务时带 `min_kit=<kit 发布提交>`：填 `devctl ship --merged` 输出的 kit 提交（发布仓库 devloop-kit 的 HEAD，`release: <版本>` 那个），不是本仓库的合并提交——kit 仓库历史独立，填本仓库提交任务会一直等。
- `secrets` 任务只读令牌名；`model` 执行端 dsh 模型 `<路由>/<模型 id>`（协议 3）；`agent` 这次用的客户端 `dsh` / `claude` / `codex`（协议 4，走签名 refs，不填用本机默认；桥只在装了且沙箱一致时换，第一轮定下后返工 / 续跑不再变，做不到按默认并在进度说明）。
- `expected_minutes` 预计分钟（1–1440，不签名，只算“久没动静”阈值；`from_task` 不能带）。
- `for_task` 并进这个自记任务的 `until`（只认同一个工作区里本人记的、没结束的自记任务；devhub 工作区里派的任务带它会报“不在工作区 … 里”，这时单独 `track`）；`from_task` 把没结束的自记任务原地转成这个派出任务（同号，不和 `for_task`、`depends_on` 同用）。
- `auto_close` 免审（条件见派发方规则 3；计划末尾自动追加免审步骤）；`size` 由程序按 scope 算（阈值见项目 policy 的 `large_modules` / `large_code_files`），只能往大标；算出或标了 `large` 都要配 `plan_step`，被拒时报错写明超了哪个阈值。
- `design` 设计敏感路径：`scope` 明写 `design_paths` 里的路径（默认 ARCHITECTURE、PROTOCOL、CONSTRAINTS、AGENTS、模板、knowledge、release.sh、install.sh）时要带已答的“设计”待定项编号（`ask_owner` 类别“设计”，答了它的状态是 done）；没带、还没答或被否决都拒，改 scope 同样重查（编号在派任务时追加到 plan 末尾一条，改 plan 时补回；改 scope 时先从 plan 读，老任务再看 summary）。
- `plan_first` 先出方案：执行端不改文件，用 `devctl lean done "<说明>" --blocked "方案待确认：<做法、改哪些文件、风险和替代方案>"` 交方案，`pending` 标 `plan_review`。
- `check_only` 布尔：只跑门禁检查（设计、静态检查、scope 点名、规格行、大小 / 拆分、hosting），不签名、不派发、不改本机关联、不记规则事件；拦截照样报错，通过返回 `{check_only: true, ok: true}`（有提醒带 `warning`）。`run_command` 也有这个参数。派前自查用它，D-3 只统计真派出去时被拦。

`dispatch_task` 的写法规则：

- `plan` 直接写“已查过：在 `文件` `函数`（行号），它现在做……，改这里”（行号写第 N 行 / L N / 文件:N 任一）；不熟、没深读的区域写“未查：在 `目录或文件` 里找什么”，至少带一个仓库路径或目录，例：`未查：在 devloop/lib/devbridge/ 里找收尾写进度的地方`。熟悉的写已查过、不熟的写未查，两者有其一即可；不为填已查过去深读。`verify` 只写一条（本框架仓库 `cd devloop && make verify`，装进项目写项目自己那条、只维护记忆写 `devloop/bin/devctl check`；要 macOS 能跑），全量由派发方合并前跑。
- 只读 / 核对类任务让执行者把结果写进 `lean done` 的说明（可加 `--anomaly`），不改仓库文件的任务 `verify` 用 `git diff --quiet HEAD`；不要写“只写 devloop/state/artifacts/<号>/summary.md”（执行者 worktree 里没有这个目录，summary 由 `lean done` 写到主仓库）。只读调查类免审任务（`auto_close` 且不带 `for_task`）的 `plan` 按派发方规则 3 写“方法：…”和带仓库路径的“已查过：…”或“未查：…”各一行（不要求行号、不要求测试档）；部署任务（带 `for_task`，或标题以“部署”开头）、命令、配置令牌任务不查。
- `plan` / `summary` / `acceptance` / `title` 里点名的文件不在 `scope` 直接拒（测试、文档按 `auto_scope` 算；命令、免审、配置令牌任务不查文件），字段超 devhub 上限也直接拒并报字数（上限见 `docs/runbooks/closeout-gates.md`）；和跑着的任务范围重叠时结果带 warning，只提示、照常派出。
- 改代码的任务 `scope` 要带 `devloop/architecture.json`：改了场景引用的函数名、文件搬家或删文件，`test_arch` 的 `test_architecture_up_to_date` 会挂。
- 任务偏大是关卡：看代码文件数（去掉测试、文档、配置）、验收条数（含 `make verify`、`测试通过`、`verify 通过` 的条目不数）。代码文件达到项目配置的 `large_code_files`（默认 4 个）或验收超过 3 条要 `split_reason`，为空拒派，填了照常派出、理由拼进 summary（进签名）并仍带一行偏大说明。模块数不再只提示：按上面 `size` 的规则判，达到 `large_modules` 就要 `plan_step`（`arch.touched_module_names` 读 `devloop/architecture.json`）。命令、免审、配置令牌任务不查。是否拆按是否互不依赖判断。

## 环境与静态检查

新项目接入后，先在主仓库根按 `devloop/knowledge/ENVIRONMENTS.md` 装好本机依赖（`.venv`、`node_modules` 这类），并按主语言装好静态检查（lint + 类型检查，默认建议见该文件），实跑通过后把命令登记进「静态检查」一行。

每个任务都要用、执行端 worktree 里装不了的工具（静态检查、类型检查、格式化这类，任何语言）不装进项目，在执行端机器全局安装：

- 派发方一发现缺（新项目接入、`devctl env check` 报、执行者 `--blocked` 交回缺工具）就当轮主动发给所有者——`notify_owner` 发可直接粘贴的安装命令和核对命令，同时用 `ask_owner` 记一条待装（回复末尾「待你定」也列上），不等所有者问。
- 先用 `run_command` 或只读任务确认执行端实际用的解释器 / 路径，再给装到该解释器 / 路径上的命令。
- 所有者装好后派发方实跑确认再派依赖它的任务。
- 项目自己的依赖（`.venv`、`node_modules`、cargo 依赖）仍按项目装。
- 没跑通前不派依赖这套环境的改代码任务。

登记与首跑：

- 空仓先记“待定”，出现语言清单文件（`pyproject.toml`、`package.json` 等）后的第一个任务里补齐；没有合适工具写“无（原因）”。
- 没登记时目录地图会提醒、桥也会报给派发方（`devctl env check`）：收到就当轮派安装任务（按语言加配置、装工具，先全仓跑一遍：真 bug——未定义名字、语法错误、类型错位——本任务修掉或拆成修复任务，风格类和误报记进基线；命令登记进 `ENVIRONMENTS.md`，送审），装好登记前不派这个仓库改代码的任务。
- 之后门禁拦新增，改到哪个文件就连带修掉它的存量问题，基线只减不增。
- 项目可选在 devloop/REVIEW.md（主分支）写本项目审查红线，可选加「冒烟验证」一节登记合并前 / 上线后要手工跑的冒烟步骤和命令；这两项都只放主分支，
  改 devloop/REVIEW.md 会被 audit-brief 强制升为高审，审查简报会把主分支版本拼进中 / 高等级简报（不读被审分支的版本）。

## 开工分段与用时

开工状态行里的“开工分段”（例如 `devctl T-x in_progress：…；开工分段：代码就绪 +Ns、领到 +Ns、已启动 +Ns`）从任务真正能开工的那一刻起算，起点取三者最晚：任务的 `created_at`、`deps_done_at`（最后一个依赖完成时 devhub 推的 `task.deps_ready`）、最近一条 `changes_requested` 审计的 `created_at`。这几项跟着事件记在本机，开工时不再回查 devhub；旧记录缺 `created_at` 才退回一次远程任务。

- 有依赖时另列 `等依赖 N 分`（N = 依赖完成时间 − 任务 `created_at`），返工任务另列 `返工起点：审计后`。
- 等依赖的命令任务收到 `task.deps_ready` 后直接用事件里的任务快照再领一次，依赖满足就执行；本机 entry 记 `deps_ready_at` 表示收到过（兼容轮询看到它就可以收掉）。没有任务快照才回查一次。
- 缺这些字段的旧 devhub 仍照常开工：分段退回任务 `created_at`，不报错、不挡推 `in_progress`。
- `[用时]` 里按起点算的等待用同一口径，不把等依赖和返工前的时间重复算进去。

## 监视（watch）

派发方监视用 `devloop/bin/hub watch --workspace <工作区> --alerts`（后台跑，`> /tmp/watch.log 2>&1 &`，再 `tail -f` 看）：只打上报频道的留言（每个执行端一条线程都看）（`[桥告警]` 原样、其它“上报 …”）和任务转送审 / 卡住（“待审 …”“卡住 …”），启动时取一次基线，之后只按事件推送出行（不轮询列表，断线按游标回放），同一项只打一次，不读进度文字；也会报待开始超过 5 分钟没人领的任务（每 60 秒查一次，同一任务只报一次）。断线自动重连，`--timeout S` 到点退出（一行都没输出时退出码 3）。要看某个任务的进度仍用 `--task <任务号>`（默认只推送审 / 卡住 / 失败 / 完成，进度加 `--only progress`；`[心跳]`、`[用时]` 不输出）。

派发方按自己跑在哪挂监视（走 devhub 长连接推送，不用定时查）：有本机 shell 时一律后台挂 `hub watch`，禁止循环调 `wait_event` 或设高频 schedule 轮询 pending / get_task（连续调用会触发 G-poll-loop 提醒并记规则事件）；`wait_event` 仅用于无 shell 的纯远程 MCP 客户端或单次 ≤30 秒短等。
- 本机常驻的派发方（自己的电脑、服务器上一直开着的会话）：`hub watch` 常驻跑着、逐行看就行，不用别的。
- 云端会话派发方（会话不常驻、后台任务最长 2 小时、容器闲置会被回收）：`hub watch` 不会因为一件事就退出，接 `| tail` 放后台什么都收不到。要写成“收到第一条事件就退出”，用 macOS / Linux 通用的 Python 逐行读 stdout，靠后台任务结束唤醒会话；醒来先查看板补挂上之前已有的事、处理完再重挂：

  ```python
  import subprocess
  proc = subprocess.Popen(["devloop/bin/hub", "watch", "--workspace", "<工作区>", "--alerts"],
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1)
  line = proc.stdout.readline()
  print(line, end="", flush=True)
  proc.terminate()
  ```

  容器被回收时监视跟着断、也叫不醒会话，另配一个定时叫醒（如每 2 小时）兜底：醒来补查待审 / 卡住 / 待回复，并重挂监视。
- 两种派发方可以同时在一个工作区：都订阅同一批推送，各管自己派的任务。

巡检一条命令出结论：`devloop/bin/hub patrol [--workspace <工作区> ...] [--thread <工作区>#THR-xxxx ...] [--hours 4] [--json]`；每项一行“正常：…”/“要处理：…”，退出码 0 正常、1 要处理、2 连不上 devhub。

## 每小时汇报（hub report）

有任务在跑时每小时给所有者一条进度，没活动不打扰：

```bash
devloop/bin/hub report --workspace /acme/repo --since 1h
devloop/bin/hub report --workspace /acme/repo --since 1h --proposals /tmp/report-proposals.md --send
```

固定内容：窗口内合并 / 关闭的任务（号、标题、合并提交）、进行中 / 待审 / 卡住、关键用时（派出→拉到、会话、收尾、返工轮，各列中位和最大，返工轮带是否接原会话）、待你定；有信号时再加“我想调整的”。窗口内没有任何任务在跑、没有合并、没有待审 / 卡住时不生成，退出码 3。

信号（窗口内，按这个顺序）：同一返工标签 ≥2、同一慢步骤告警 ≥2、命令任务 blocked ≥2、上报线程有派发方没处理的留言、PR 标题含“撤回”/“Revert”、规划里能派没派。最后一条指：进行中的规划里有未勾步骤，没有未关闭任务挂着（按 `plan_step` 关联），依赖的步骤都已勾或已派，且规划文件 10 分钟没改；它读派发方本机的 `track-current` 状态和当前仓库检出的 `plans/`，在别的机器或没有本机状态时不会出这条。没任务在跑、整点汇报不生成时，由执行端的桥主管每小时跑兜底（没有进行中且还有未勾步骤的规划就跳过、不连 devhub）：第一次看到能派没派就报派发方，1 小时还没处理再通知所有者一次（状态记在执行端本机）。`devloop/bin/hub plan-watch --workspace <工作区>` 留作手动跑，跑前可以用 `devloop/bin/devctl plan idle` 判断（没有进行中且还有未勾步骤的规划时退出 0）。

`--proposals` 每个信号一行：`<信号>：<问题>；<改法>；<代价>`，或 `<信号>：不提：<原因>`；“能派没派”只认 `已派 <任务号>` 或 `不派：<原因>`。六种写法（行首的 `·` 可留可去，草稿里的行可以直接粘回去）：

```text
返工标签 [做法不当]：同一原因返工两次；把规格里那段写清；多花 10 分钟
慢步骤 runner：主循环每轮慢；把拉取拆出去；多一次往返
命令任务 blocked：连续两条命令失败；补白名单；等一次配置
上报线程待处理留言：执行端上报后没人回；排一次处理；占用一次会话
PR 撤回：有人在撤回合并；先问原因；晚合并一轮
能派没派 派发方工具与检查点#6：第 6 步一直没派；已派 CLD-2430
```

有信号缺条时 `--send` 不发、列出缺哪几条、退出码 2；不带 `--send` 只打印草稿和缺的信号。发送走 `notify_owner` 同一通道（Lark）。

## 合并（ship）

核对规则（审计关、试合、全量、合并后证明）见 `docs/runbooks/closeout-gates.md`“合并关口”，这里只列怎么用。

`devloop/bin/devctl ship <任务>` 直接跑，不用包装脚本、不用先手工 `git merge origin/main`：开头先 fetch origin/main、本地 main 只快进（有 origin/main 上没有的提交或已分叉就停，不自动 merge）；工作区取 `DEVLOOP_WORKSPACE` / `DEVHUB_WORKSPACE` / `state/project.json`，私钥按 devsig 顺序取 `DEVLOOP_SIGNING_KEY_FILE` / `DEVLOOP_SIGNING_KEY` / `~/.config/devloop/signing/`，devhub 地址和令牌取 `DEVHUB_URL` / `DEVHUB_TOKEN`（再读 `dispatch.env`，地址缺省 hub 默认）。缺工作区或私钥时报错说清怎么给；快进失败时说清是未提交改动还是未跟踪文件挡路。`--dry-run` 不签名，缺私钥只警告。

1. `ship <任务>`（可带 `devhub: <devhub 分支>`）：先查派发方代码不落后 origin/main（MCP 不热加载，落后就停，`git merge origin/main` 后重连 MCP），再过独立审计关，试合进最新 main 并跑全量，过了推 `merge/<任务号小写>`，输出“可以开 PR：merge/<id> → main”。
2. 开 PR `merge/<id>` → main，用 merge commit 合并（不 squash）。
3. `ship <任务> merged: <合并提交或 PR 号>`（devhub 也合了带 `devhub_merged`）：核对只有审过的代码、查测过没有，再派部署 → 关任务 → 发 kit（内容变了才发）→ 不派金丝雀。
- 试合和最新 main 冲突：分支上都是执行端的提交就自动退回执行端（`changes_requested`，意见第一行 `[合 main]`，只合 main、不算返工）；分支上有派发方补的提交（作者不是 `devctl` / `devloop-bridge`）不退回：执行端推不上远端头（CLD-2433），停在“分支上有派发方的提交 <提交号>”，派发方自己 `git merge origin/main`，推到自己的分支后用 `--branch` 重新 ship。
- 只合了 devhub、没有 devloop 任务要合：`devctl ship --devhub-merged <devhub 的 40 位合并提交> --for-task <自记任务>` 只派部署（只改文档 / 测试不派；`--dry-run` 只说会派什么），不合 devloop、不跑全量、不关任务、不发 kit。MCP 的 `ship` 只给 `devhub_merged` 时走同一条路；远程模式仍拒绝它。

`dry_run` 只说会做什么；批量 `ship batch: [A, B, C]` 只跑一次全量，之后 `ship batch: ["A=<PR>", "B=<PR>"]` 逐个关；`ready: true, limit: N` 自动选审过的。

- 改 vendored 客户端（devhub 的 `client.py` / `wslib.py` / `cron.py`）时上线顺序是：devhub 合并 → 在 devhub 跑 `make vendor` 同步到 devloop → 发 kit → 各端桥换版 → 才部署 devhub 服务端（新服务端要新客户端，旧桥没换版就部署会断；和“先部署 devhub 再发 kit”的常规顺序相反）。`ship --merged` 会逐字节比对最终 main 和本机 devhub，没同步就停。ship 合并 devloop 任务前也按合并结果的 `devloop/lib/wsclient/VENDORED` 第一行读 devhub 提交号、逐字节比对三个副本：副本被直接改过、和 VENDORED 对不上就停（先 fetch 一次本机 devhub，还是没有那个提交也停），先在 devhub 改、`make vendor` 同步后再 ship。
- `ship --batch --merged` 要把 main 上这批之外新合并的任务一起写进 batch（有别的提交就停并列出）；全量没过时这批一个都不关（停在关任务之前），PR 已合不等于任务已关：事后按任务号 `get_task` / `pending` 核对云端状态再重跑。

## 发布后：不派金丝雀

改了任务线或 devctl 的发布后，跑一次 `devloop/bin/hub selftest rework --workspace <工作区> --assignee <执行端>`：自动派文档探针、要求返工一轮、核对第 2 轮接原会话，再取消探针（退出码 0 通过 / 1 失败 / 4 超时）。

发布后不派金丝雀；下一个真任务的开工行带 kit 版本（`devctl T-x in_progress：kit <版本> · 标题`），那个任务因框架问题失败就停止给这台派任务、先修框架。

## 在途一览（`devctl wip`）

重启后先看 `devctl wip [--fetch] [--json]`（默认不联网，`--fetch` 才同步远端）：本人没结束的自记任务、指派给本人的、已送审的，每行给 worktree、分支、本地 / 远端头、未提交数、最新审计是否等于分支头（同 `ship.audit_gap`）、是否已合 main、下一步。

## 审计简报（`devctl audit-brief`）

派审查前用它生成简报：`devctl audit-brief <任务> [--base <ref>] [--since <sha>] [--ref <分支|提交>]`。任务、验收、范围从 devhub 取，分支按 `wip` 同一套找；等级按任务签的 review_level 和实际改动算（只升不降，`--tier` 只保留兼容）。远程派发方也可用 MCP 只读工具 `audit_brief`（`id` 必填、`workspace` 可选）：从 devhub `get_task` 取任务与 `changes.files`，不依赖本地 git，返回同样的等级和标准简报 markdown。
- 低：只改知识 / 文档 / 规划 / 配置值 / 白名单测试文件（受保护路径、`.claude/`、测试运行器 / 辅助 / 配置永远不算低），免审随批合并。
- 中：一个审查员只做三件事——改动对照验收、核对 verify_result.ok 与覆盖范围并逐行读完整 diff（含测试改动，查偷改测试与吞异常）、仅在有疑点或 verify 漏覆盖时按需局部复跑测试，只报挡合并的问题。
- 高：中的三件事 + 查改动函数的所有调用方。
- 项目主分支有 devloop/REVIEW.md 时，中 / 高等级简报会拼入「## 本项目审查红线（来自主分支 devloop/REVIEW.md）」一节（超过 4000 字截断）；
  从默认主分支的 devloop/REVIEW.md 读，被审分支改了这个文件不生效且强制升为高审。项目可选在其中写「冒烟验证」一节登记手工冒烟步骤。
- “不挡合并的发现”里的后续是非阻断的，最多列 5 条。
没有攻击用例。审计者照简报格式回：通过第一行 `独立审计通过：<短提交号>`，否则 `REWORK` 加 文件:行。

## 由谁做（assignee）

- 不填 `assignee` 用项目默认设备（`presence.list` 的 `default_device`）；没有默认设备、或 presence 取不到（还不知道承载）时拒派，要写 `assignee`。
- 选执行端（如 `dev-1`）：要在 Mac 上跑、改代码多、能并行的活。
- 选派发方自己（如 `cloud-1`）：执行端不在线、几行小改、或必须用派发方的连接；照常开分支、PR、全量，审查后走 `devctl ship` 合并关闭；不建派单、自己做的事用 `track` 记（派发方规则 5）。
- 改派：`amend_task {id, assignee}`（签 v2）；执行中 / 卡住的回待开始，桥验签后停执行者、取消本地副本，回来重新拉取（本地号 `<号>-rN`）。
- `amend_task` 可同时带 `status`（`ready` / `in_progress` / `blocked` / `review`，不能改成 done / cancelled）：blocked 的任务改完 scope 可带 `status: in_progress`；不带 `status` 时，改过的已签字段验签落地后桥也会叫醒执行者按新内容继续（见改已派任务）；只是补留言用 `post_message`。
- 一个任务一个号：先 `track` 的活交给执行端用 `dispatch_task` 带 `from_task`，不要另派 + `for_task`；拿回来做用 `amend_task` 改派给自己。

## track

- 自记任务（assignee 是自己、不签名、执行者不领、done 不要审计）：新建填 `title`，更新填 `id`；`status` = todo / doing / review / blocked / done / cancelled（review = 交独立审计），`note` ≤500 字，`step` = 做完第几步，收尾用 `track_done`；已结束的写 note 不改状态（要改带 `reopen: true`）。
- 其余见 `docs/runbooks/closeout-gates.md`“自记任务（track）与钩子”：自动进度的触发点、`until`、`branch` 关联与补记、`plan` / `plan_file` 的解析、`plan_step`、结束钩子（`hub track-check`）。

## 随记（note）

所有者说“记一下 / 回头看”时记成随记，不用 track 待办代替。随记不是任务：不签名、不派执行端，账号级、不挂工作区。

- `create`：`kind`（idea 想法 / todo 待做）、`title`（≤120 字），可带 `body`、`due`（YYYY-MM-DD）、`refs`（来源编号 `CLD-…` / `DSC-…` / `N-…`，≤10 个）、`book`（本子路径）。
- `update`：`id` + 要改的字段（含 `book`）；改成 done / cancelled 时状态时间由服务器记。
- `get`：按 `id` 读一条；`board` 回四列；`list` 按 `state_at` 倒序，可筛 `kind` / `q` / `month`（YYYY-MM）和 `limit`。`board` / `list` 的 `book` 给本子路径只看这个本子，给 `目录/*` 看目录下全部，不给看全部。
- `books`：列本子（`{books: [{path, total, open}], unfiled}`）；`book_create`：建本子，`path` 如 `交易/套利`（最多两层，已有报 conflict）。
- 只读令牌只能 `get` / `board` / `list` / `books`（不能 `book_create`）；记忆包“还开着的随记”列最近 5 条想法和待做，有本子的带本子名。

## 派发方交接（handoff）

派发方换容器不丢的交接存成账号级随记：标题固定 `派发方交接 <工作区>`，正文按 `## <UTC 时间> …` 分节追加。目录地图的“派发方交接”给这条 note 的最后一节（最多 `HANDOFF_NOTE_MAX` 字符）和更新时间；没有这条 note 时退回本机 `state/dispatcher-handoff.md` 的一行指针。

```bash
devloop/bin/hub handoff append --workspace /acme/repo --file handoff.md
```

文件内容原样作为这一节的正文，时间标题由命令写；没有这条 note 就新建。命令和 MCP `note` 工具是同一份实现（`action=handoff_append`）；正文像密钥会被 memcheck 拒绝。并发风险：两个会话同时追加会各自先 get 再 update，后写的覆盖先写的（可能丢一节），交接由派发方自己串行写，不另加锁。

## 讨论记录（discussion）

何时写、写什么见 `devloop/docs/kit-preferences.md`「跟所有者沟通」；之后任何会话按编号读：

```bash
devloop/bin/hub call discussion '{"action": "create", "title": "讨论记录与看板", "summary": "定了做法", "conclusions": ["看板还是四列"]}'
devloop/bin/hub call discussion '{"action": "list", "limit": 5}'                 # 未归档：置顶在前，其余按更新时间倒序
devloop/bin/hub call discussion '{"action": "get", "id": "DSC-0001"}'            # 归档的也能读
devloop/bin/hub call discussion '{"action": "archive", "id": "DSC-0001"}'        # = update archived=true
```

- 字段：`summary`（一段摘要）、`question`、`conclusions` / `decided` / `open`（一页一句话）、`tasks` / `plans`（关联任务号、规划名）、`pinned`；上限（标题 80 字、摘要 160 字、每条 500 字、每个列表 20 条）由 devhub 校验，超了报 `bad_field`，不截断。
- 归档后不进 `list` 默认结果和记忆包，按 `id` 仍能读；`delete` 彻底删除，已派任务不受影响。
- 只读令牌（view / audit）只有 `get` / `list`；执行端、讨论身份没有这个工具。
- 记忆包末尾“最近讨论”列未归档前 5 条 `DSC-编号 标题`；devhub 没有这个动作或读不到时这一节不出现，其余内容不变。

## 执行者精简模式（唯一的执行方式）

桥在每个任务的独立克隆里起执行者，执行端 MCP 只有 `report`、`peek`、`memory_context`。收尾核对用一条 `python3 tests/run.py test_a test_b`（点名相关测试；自带改动文件的 lint、并上按改动选出的测试、最后打 diff --stat），不用分几轮跑；执行者任务里不带测试名会被拒（全量归派发方）。执行者只改代码、只跑相关测试，做完 `devloop/bin/devctl lean done "<说明>" [--anomaly "…"] [--durable "…"] [--blocked "…"] [--kind input|failed]` 一条命令提交并写 summary；其余收尾由桥的程序做（见 C-003）；细节见设备桥“主管与更新”。

## 本地派发方一次性配置（所有者在自己的普通终端里做；agent 不读、不转述私钥和令牌）

```bash
devloop/bin/hub keygen --name mac          # 1 生成派发方钥匙，私钥在 ~/.config/devloop/signing/
devhub-manage issue --name mac --role dispatch --role audit --workspaces '/acme/*'   # 2 签发派发令牌
devloop/bin/hub trust add mac.pub.pem --name mac --workspaces '/acme/*' --assignees dev-1 --allow task,message,audit,schedule   # 3 执行端加信任
~/.devloop/bin/devloop install   # 4 执行端重装设备服务
```

5. 重开 Claude Code / Codex，同意加载 `devloop` MCP。

## 规划（拆成多个任务的工作先写规划，再派任务）

`devloop/plans/<名字>.md` + 同名 `.svg` 架构图，派发方写、提交到 main；桥推给面板「规划」页，引用了任务的那一步进简报。规划格式、状态值、步骤勾选（`[x]` 已做 / `[ ]` 待做 / `[-]` 不做，写了不做就优先于步骤里的任务号）、步骤引用、架构图画法、`devctl plan list` / `devctl plan tick`、钩子检查见 `docs/runbooks/closeout-gates.md`“规划文件与架构图”。

## 命令任务（不起模型）

命令已定好、不需要判断的活（只读核对、查日志、健康检查）用 `run_command`：命令逐条写进 `verify`，不写 `plan`，验收默认“命令全部退出码 0”。桥验签后直接在仓库主目录逐条跑（默认 600 秒/条；`cmd_timeout` 1–3600 秒、签进任务签名，优先于本机 `bridge.json` 的 `command_timeout`），退出码和输出末尾记进度；全部 0 自动关闭，一条非 0 置 blocked。命令第一个词要在 `bridge.json` 的 `command_allowlist` 里，不在就整个任务 blocked。没给 `cmd_timeout` 的任务，命令跑了 300 秒没有新输出就整组杀掉、置 blocked（“300 秒没有输出，已停”）；显式给了 `cmd_timeout` 的只按它停，不再套这条（`make`、`rsync` 这类安静的长命令能跑完）。

- 这些只读核对派发方自己用 `run_command` 跑，不让所有者手动执行、不派模型任务；命令沙箱只能写 `devloop/state/artifacts/` 和本次临时目录，要改本机任务状态（如关本机副本）走桥的对账（细节见设备桥“命令”）。
- 每条命令跑完（含失败那条）的完整输出（最多 1MB）先传上 devhub，再置状态。`command_output` 取：不给 `index` 列各条的 `size`/`complete`/`truncated`，给了 `index` 取一段（默认最后 64KB、带 `next_offset`，可分页）；进度里仍只有末尾 30 行，截断时注明第几条用 `command_output` 取。
- `wait`（0–120 秒，0 = 不等）派完等结果：任务到 done / blocked / cancelled 时一次返回 `status`、`blocked_reason` 和各条 `outputs` 大小；到点没结束带当前状态和 `wait_timed_out`，不用再轮询 `get_task`。
- 只想“看有没有”的命令接 `|| true`；macOS 里 `ps` 被拒，查进程用 `pgrep -lf`。白名单、沙箱、进度截断见设备桥“命令”。

## 定时任务

`schedule_create`：固定间隔 `every: "10m"`（s/m/h/d）；日历时间 5 段 cron `cron: "0 9 * * 1"`，`tz` 默认 `+08:00`。必填同任务：`assignee`、`title`、`plan`、`acceptance`、`scope`、`verify`；没有派发方私钥直接拒绝。可选 `gate`（退出码 0 就跳过这次；不在白名单 / 跑不了也算没通过、照常执行）、`until`（到期时间）、`start_now`。要改就取消后重建；`hub schedule create` 走同一个工具、同一份检查。

## 安全规则（程序强制）

- 执行端只执行信任名单里派发方签过名、在范围内的任务、叫醒和返工意见，其余拒绝并上报。
- 私钥和令牌按 C-010 处理；MCP 也不返回。

## 出问题怎么查

- 查任务为什么慢、两轮各多久：用 `run_command` 跑 `devloop/bin/devctl task trace <号>`（要机器读加 `--json`，桥日志只看最后 N 行加 `--log-lines N`），一条命令出进度、journal、桥日志、每轮分段和会话标签。
- “没有派发方令牌”：设 `DEVHUB_TOKEN` 或写进 `dispatch.env`（不要打印内容）；连不上 devhub / `handshake_failed`：地址或令牌不对；同一工具连续失败 5 次暂停 10 分钟。
- MCP 调用超时（连接断、等回复超时）：任务可能已经建好、改动已经落地，重试前先 `get_task` / `pending` 查一下再重派，别多出一条。
- 看不到 `devloop` 工具：确认在仓库根目录打开、已同意加载，手动跑 `devloop/bin/hub mcp` 看 stderr。
- 任务没人领：执行端在线吗（`~/.devloop/bin/devloop status`）、签名被拒了吗；没进展看 `devloop logs <仓库> task` 和 `devloop/state/loop/bridge/<任务>/`。排障见设备桥“排障”。
