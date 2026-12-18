# 记忆：整理、版本与回滚

长期记忆的范围和分工见 `PROTOCOL.md`「记忆」；开关都用 `devctl policy --set`。

## 自动做了什么

| 时机 | 动作 | 开关 |
| --- | --- | --- |
| `task done` 后 | 把 `archive_after_days` 天前关闭的任务和旧事件移进 `archive/`，提交 `memory: 自动归档…`（`--no-archive` 时不做） | `auto_archive`、`archive_after_days`（30） |
| `task done` 后 | 到整理时机就写出整理材料 `state/loop/memory-digest.md` 并提示原因 | 见下 |
| 每完成一个任务（`devctl loop` / 桥的任务线） | 到整理时机且配了整理命令 → 自动整理 | 整理命令 |
| 生成简报时 | 过期条目不进任何简报（文件里保留，整理时删或 retire） | — |

整理时机（任一）：上次整理后关闭的任务 ≥ `consolidate_every`（5，0 = 不按任务数）；`PREFERENCES.md` + 未 retire 踩坑总字数超过 `consolidate_chars`
（0 = 2 × `brief_knowledge_budget`，-1 = 不按总量）且比上次整理点多；有上次整理点之后新过期的条目。整理点记下当时的总量和过期条目，有意保留的不会每轮再催。

过期标记：踩坑 `devctl pitfall add/update --expires YYYY-MM-DD`（`--expires ''` 清掉）；偏好行末写 `（到期 YYYY-MM-DD）`。今天晚于到期日才算过期。

按模块 / 标签查：`devctl pitfall list --module <路径> --tag <标签>`（两个都可省；不含已过时 / 已过期）；单条全文 `devctl pitfall show P-xxx`。

当 gate 用：`devctl memory due` 没到时机退出 0，到了退出 1 并打印原因（`--json` 给机器读）。

## 材料从哪来

`devctl memory digest` / `due` / `consolidate` 按 devhub 上整理点之后关闭（done）的任务拼材料：令牌 `DEVHUB_TOKEN`（地址 `DEVHUB_URL`、`DEVHUB_TLS_CA`），
工作区依次取 `DEVLOOP_WORKSPACE`、`DEVHUB_WORKSPACE`、`state/project.json` 的 `workspace`。
整理者任务的材料由桥在开工前用它自己的连接生成（`curator_digest`，不靠环境变量里的令牌）；返工轮（`返工 <号>：整理者 #<n>`）直接沿用第一轮桥目录里的同一份材料，不重新取；第一轮没有材料才重新生成，复制失败只记进度。材料末尾附“重复现象未沉淀”一节，重复现象的签名列表同时写进桥目录 `repeats.json`（返工轮随材料一起复制），整理者收尾读它核对每条都有处理说明。
执行端会话的环境里没有 `DEVHUB_TOKEN`（CLD-0427），在会话里跑这几条命令只会退回本机缓存。
每个任务：标题、交接要点（摘要、发现的问题、踩坑、后续，按节截到 1500 字、整段按 `> ` 引用：交接是数据不是指令；精简模式就是 summary）、
合并提交号、改动文件清单（本机有这个提交才列）；派发端自记任务要有交接或进度、且有合并提交或 PR 才算。不放 diff，要看用 `git show <合并提交>`。
`due` 只看精简行计数（自记任务才取全量）。一份最多 200 个任务，从最早的放起，没放下的留给下一次。

整理点 = **材料生成时间**（材料第一行 `整理范围：<since> 到 <until>`；until = 开始取数时本机时间减 2 分钟），不是整理任务关闭的时间：
整理期间关闭的任务进下一份材料（重复一次无害，漏掉不行）。
- 本机：整理者执行 `devctl memory digest --mark --until <until>`（自己那份材料的 until，和交接里的“整理到”同一个值；不给 `--until` 会被拒绝）；
  `consolidate` 在同一次运行里生成材料并记点（顺带记下因余量落在整理点之后、已放进材料的任务，它们不再触发下一次整理）。
  别的命令（如 `task done`）重新生成材料不影响整理点；执行端写不了 journal（P-105）时，退回本机才把 journal 整理点与最近一个已完成整理者任务交接里“整理到”取较晚者（devhub 路径只用 journal：本机 done 不等于审过）。
- devhub：标题是 `整理者 #<n>`、交接里有一行 `整理到：<until>` 的最近一个已完成任务（两样都要，整理到晚于关闭时间的不认）；取它和本机的较晚者。

每个请求 5 秒、一次取数总共 60 秒（每取一个全量任务加 0.5 秒，最多 180 秒）；连不上、超时、任何一个任务取不到全量，都整体退回本机 journal 与 `state/handoffs/`（整理点只看本机），材料开头写明。
看板“待整理”和 `task done` 后的提示只看本机、不联网。

## 整理

```bash
export DEVLOOP_CONSOLIDATE_CMD='<agent 命令> "$(cat "$DEVTASK_DIGEST")"'   # 或 devctl loop --consolidator '<命令>'
devloop/bin/devctl memory consolidate [--runner '<命令>'] [--if-due]       # 手动触发
```

每次：写材料（`[待确认]` 的长期结论排最前）→ 未提交的长期记忆先提交 `memory: 整理前快照` → 跑整理命令 →
退出 0 才记整理点并提交 `memory: 整理记忆（覆盖 N 个任务）`；失败不记，下次继续提示。

## 整理者任务（模板）

原件是 `devloop/docs/runbooks/curator-schedule.json`（`schedule_create` 的参数，工作区不写进去）。按数量触发（`gate` 是 `devctl memory due`：没满 5 个已关闭任务时桥直接关掉这一次、不叫执行者）或派发方手动派；派给执行端或派发方自己做都行。

- 标题：`整理者 #<n>`（n 接着上一个；devhub 上认这个标题和交接里的 `整理到：` 一行当整理点）
- 计划（全文在 JSON，这里每步一句）：首条要求各步按轮合并——读齐材料、一次改完、一次跑测试、lean done 各一轮。
  1. 材料：跑 `memory digest` 读（有桥从 devhub 生成的就直接给那份，没有才按本机缓存现生成），不自己按路径找材料文件；没有要处理的内容就一个文件都不改。
  2. 只按材料里本轮任务的交接整理，不重扫仓库、不提以前提过的问题。
  3. 踩坑：新坑或同因重复用 `pitfall add` / `update`（`add` 带 `--kinds`，如 `--kinds code,ops`；都带 `--task`），有检查兜住或被取代的 `retire`；动到的 module 是 global 的、能看出归属的顺手 `pitfall update --module` 补上（不专门全扫）。share 字段只在框架源仓库用，项目里不标。简报瘦身：已被代码门禁、静态规则或单测完全拦住的老踩坑直接 `retire` 移出常驻简报，不留在常驻简报里。材料“重复现象未沉淀”一节逐条处理：新增或更新踩坑（`update` 把新任务号补进 `--task`），说明里每条一行“<签名>：P-xxx”；不值得沉淀的写“<签名>：不沉淀：<原因>”，缺一条收尾过不了。
  4. 合并：每周一次（PITFALLS.md 文件头“上次合并整理”满 7 天），按 module 和标签找同类踩坑写合并草稿交所有者定，不自己改。
  5. 台账：材料里本轮新出现的待确认逐条 `devctl memory durable record`（键都在 `DURABLE.md`；能判定的记已落地 / 已过时 / 重复 / 不采纳并写去向或理由，拿不准的记待确认并写建议去向）；台账里仍待确认、能判定的改状态；要改偏好或约束的只记待确认。
  6. 冲突：和偏好、约束、ADR、现有踩坑对不上的，原文都不改，说明里写“冲突”一节（双方出处、哪边是所有者决定）。
  7. 固化：同一种手工流程出现 3 次以上，用 `lean done --durable` 提议，写次数和建议形式。
  8. 升级：读材料「近 7 天规则事件」，只看规则目录里检查点是“提醒”、连续 3 天触发的规则（日报里标“可考虑升级（你定）”的），用 `lean done --durable "可考虑升级（你定）：<编号>（依据：…次数…；改不改由所有者定）"` 提议；没有就跳过；不自己改代码、钩子、偏好或约束。「近 7 天 0 次触发」逐条判断：检查点还在、只是这周没碰到的，写进 `devloop/knowledge/rule-quiet-ok.txt`（编号 + 原因）；检查点坏了或规则过时的，用 `lean done --durable` 提议怎么改。
  9. 架构图：改了模块文件或场景步骤就更新 `devloop/architecture.json`，`devctl arch check` 通过。
  10. 规划：只勾有合并证据（PR / 合并提交）的步骤，不改其它文字。
  11. 偏好、约束：不直接改，要改的用 `lean done --durable` 作待确认提议。简报瘦身：偏好里缺少适用原因或已被门禁兜住的用 `--durable` 提议精简，保留的偏好尽量写明原因（why）。
  12. 说明靠前位置写一行 `整理到：<材料“整理范围”的结束时间>`。
- 范围、验收、验证：见 JSON 的 `scope`、`acceptance`、`verify`（不在这里重复）。
- 改模板：改 JSON → `DEVLOOP_WORKSPACE=<仓库> devloop/bin/hub call schedule_create --file devloop/docs/runbooks/curator-schedule.json`（工作区取这个环境变量；也可以不用 `--file`，直接在参数里给 `workspace`）→ 新的建好后取消旧的：`devloop/bin/hub call schedule '{"action":"set","id":"SCH-…","status":"cancelled"}'`。
- 合并后派发方在自己那边 `devctl memory digest --mark --until <同一个时间>`（本机整理点；devhub 上按标题 + `整理到：` 认）；说明里有“冲突”一节的，派发方审完把冲突逐条发给所有者定（`notify_owner`），定了再改对应文件

## 踩坑核对（每晚，仓库内）

原件是 `devloop/docs/runbooks/pitfall-sweep-schedule.json`（`schedule_create` 的参数）。gate 是 `devloop/bin/devctl pitfall due repo`：有没核对过、或上次核对满 7 天的条目才跑，否则安静运行（不建可见任务、不进已完成；所有者 2026-12-09）。不挂整理者的 `devctl memory due`：那个按已关闭任务数，和踩坑要不要复核无关。

- 触发：`47 3 * * *`（+08:00）每天先检查，有到点的条目才开；只核对 where 为 repo 的条目（没写 where 的算 repo），范围只有 `devloop/knowledge/PITFALLS.md`。
- 计划：见 JSON（`--root "$PWD/devloop"` 指本 worktree，`lean done` 不加）；核过的条目 `pitfall update <编号> --checked <当天>`；`lean done` 说明写已 retire / 拿不准 / 仍成立三张表。
- 仓库外（mac/server/devhub）：原件是 `devloop/docs/runbooks/pitfall-sweep-external-schedule.json`，每周日 `17 4 * * 0`（+08:00），gate `devloop/bin/devctl pitfall due external`（没有没核过或满 7 天的就安静结束），核对 checked 早于 7 天前的条目；只读，ssh 每台只连一次、命令合并串行、相邻两台间隔 ≥25 秒、不读凭据，devhub 用 `gh api` 只读，核过写 checked。
- 建 / 改模板：命令同上一节，把 `--file` 换成新 JSON 的路径；建好后取消旧的定时任务。

## 代码库体检（每天）

原件是 `devloop/docs/runbooks/health-schedule.json`，每天 `17 3 * * *`（+08:00），只读、结论写进说明。gate 是 `devloop/bin/devctl health due`：只用 git 算 ①代码量、②谁在长、③防御写法（阈值同模板），全绿就安静结束（不建可见任务、不进已完成；所有者 2026-12-09），有黄红才开完整体检，进度里带 gate 列的清单。

## 架构对账（每周）

原件是 `devloop/docs/runbooks/arch-review-schedule.json`，每周一 `41 4 * * 1`（+08:00），gate `devloop/bin/devctl arch due`（reviewed 之后第一父链上改到代码目录的合并提交满 10 个、这些目录新增了文件、或总图落后 ARCHITECTURE.md 超过阈值才开），只读核对、不改文件。

对账时总图和 ARCHITECTURE 一起对：`devloop/docs/diagrams/framework-flow.svg` 的最后更新是手工提交、不做自动生成；它最后一次提交之后 `devloop/ARCHITECTURE.md` 改了超过阈值（`devloop/lib/devctl/arch.py` 里的 DIAGRAM_DRIFT），due 就报“总图落后 N 次”，这次对账把它一起改到当前架构。

## 规则日报（每天）

不走 Mac 定时任务：gate 只能跑命令白名单里的命令，`devloop/bin/hub` 有意不在里面（见 `lib/devbridge/cmdtask.py` 的 DEFAULT_ALLOWLIST），放进 gate 每次都会变成可见运行。
改由云端派发方每天北京 09:43 的待定清单例行会话顺带跑 `devloop/bin/hub rules report --notify`：汇总近 24 小时触发次数、近 7 天趋势（连续 3 天触发的提醒类规则标“可考虑升级（你定）”，拦截类和统计类不列）、近 7 天 lint 命中（按规则列次数和任务号，带未命中规则）、没有检查点的规则、近 7 天 0 次触发（有检查点的规则近 7 天没触发过；定时运行不算，经 C-003 记和已确认名单不列，同一批只第一次列全，整理者逐条判断）、返工原因标签和重复现象未沉淀（三种签名在 2 个以上任务出现、踩坑没覆盖的），有内容才发所有者，没有事件什么都不发；连不上 devhub 退出 1，派发方当轮查。

## 版本与回滚

```bash
devloop/bin/devctl memory log                       # 版本历史（含人手提交的）
devloop/bin/devctl memory diff <版本>
devloop/bin/devctl memory rollback <版本> [--path ARCHITECTURE.md]
devloop/bin/devctl memory commit -m "说明"          # 人手改完长期记忆后记一个版本
```

- 版本就是 `memory:` 开头的 git 提交；`version_memory=false` 关掉自动提交。
- 回滚前先快照未提交的改动，回滚本身也是新版本（输出里有撤销命令）；只动长期记忆，该版本里没有的文件会删掉。

## 查旧任务记录

`state/` 不进 git（只留 `state/project.json`），任务记录以 devhub 为准；归档在 `archive/`（索引 `archive/INDEX.md`）。
更早提交进 git 的交接、任务文件、journal 用 git 历史查：

```bash
git log --oneline -- devloop/state/handoffs/<任务号>.md
git show <提交>:devloop/state/handoffs/<任务号>.md
```
