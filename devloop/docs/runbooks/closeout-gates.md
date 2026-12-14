# 收尾关口与规划关口（MCP）

## 收尾四项（都可省略）

派发方 `track_done` 和 `close_task` 的四项可省略（`track` 只写 status=done 不带收尾字段时照旧按任务推断）：省略时按任务 / 改动推断，推断值记进任务进度。
执行端没有收尾工具（CLD-0762 删掉了完整模式和执行端 `finish`）：桥的程序收尾（`lib/devbridge/lean.py`）直接走 devctl 的 `accept → handoff → done` 门禁，不经四项。

程序收尾 `done` 时发规则事件（`lean_closed`）：`C-014` 改了架构引用的文件没写“架构：”、`L-Rn` 本任务 lint 报过 error 的每条规则（同一任务同一规则一次，detail“lint 拦下：<规则一句话>（<第一个命中文件>）”）、`C-007` main 上本来就挂的测试、`C-013` 收尾连续没过卡住。

| 项 | 写什么 | 省略时 / 查什么 |
| --- | --- | --- |
| `docs` | 改了的文档路径，或 `"无需更新：<理由>"` | 按改动里的 `.md`、`docs/` 推断；没写理由、路径不在改动里、写“只读”却改了代码 → 只提醒 |
| `pitfalls` | 新记的踩坑编号（`P-031`），或 `"无"` / `"无（说明）"` | 省略按“无”；写了就查 `knowledge/PITFALLS.md`，查不到拒绝 |
| `rules` | 新规矩写进的 `C-xxx` / `PREFERENCES:<原文片段>`，执行者写 `[待确认] <规矩>`，或 `"无"` | 省略按“无”；写了就查 `CONSTRAINTS.md` / `knowledge/PREFERENCES.md`，查不到拒绝 |
| `plan_step` | `<规划名>#1`，或 `"不属于规划"` | 按任务关联的规划步骤带出；写错、步骤不存在只提醒；步骤没勾、规划完成后 `ARCHITECTURE.md` 没更新各提醒一次 |

改动从哪来：`track_done` = 关联分支上任务建立后的提交（没关联分支不推断）；
`close_task` = 合并提交相对第一个父提交（单父提交时估算）。查不到或估算的只提醒。
执行者的踩坑和规矩由整理者任务定期补记；派发方 `close_task` / `track_done` 关闭时照常填。

执行端交接时进度还没到 `[m/m]`（跳步没记）：`devctl` 在提交交接前补一条 `[m/m] 全部步骤完成（已提交交接；跳过记录的步骤见交接）`，中间步骤不补，审计以交接为准。

## 实测任务的派发方步骤（`ship`）

`retest` 里只有派发方能做的步骤（派任务 / `dispatch`、签名、审计 / `audit`、合并 / `merge`、关任务 / `close_task`、发 kit）要在开头写 `【派发方】`：
带前缀的步骤不进实测任务计划，原位写成“等派发方完成「<步骤>」（看任务线程）后观察结果”，`ship` 输出另列一行“派发方要做的：…”。派发方按这行做完，再看实测任务的结果。
不带前缀的步骤原样进执行端计划：不按关键词猜，提到合并 / 签名 / release 也照样执行。

`ship --merged` 关任务、发完 kit 后自动派「实测：<原标题>」的免审任务（plan = retest；发布 kit 后签 `retest_kit`，桥换到该版才领取开工），结果是面板上的一条任务；没写 `retest` 就在输出里提示一句。

## 合并关口（`ship`）

`ship`（`lib/devmcp/ship.py`，批量在 `lib/devmcp/shipbatch.py`）的每道关都自动查，派发方只看结论。

**合并前**

- 派发方代码落后：`devctl ship` 开头先同步 origin/main（fetch → 本地 main 只快进；本地 main 有 origin/main 上没有的提交、已分叉、快进不了就停，不自动 merge / reset，什么都不合）；MCP 的 `ship` 按进程加载时的 HEAD 判（不热加载），落后就停（“派发方代码落后 origin/main N 个提交：git merge origin/main（不是 --ff-only）后重连 MCP”）；合并后只差刚合的那几个 PR 不算落后。
- 送审分支与提交：`branch` / `commit` 参数 > 自记任务（origin 上最新提交正好是唯一一条独立审计提交的那条分支）> 桥写的“分支 X 提交 Y”里的分支 X（按 origin 当前头合，不用进度里的提交 Y：派发方之后可能补过提交）> `track` 关联的分支。
- 独立审计只有一条规则（`ship.audit_gap`，ship、`ship --ready`、`devctl wip` 共用）：最新一条独立审计是通过，且审的就是要合的分支头。派发任务取 devhub 里执行者以外的人记的、id 最大的审计（自己排，不靠 devhub 给的顺序）；自记任务取进度里最新一条 `独立审计通过：<提交号 12–40 位>`（整条进度以它开头、前面只许空白，“未独立审计通过：…”、引述、句中提到都不算；带 `step` 记也不加前缀），ship 在仓库里解析成完整 40 位再比；devhub 审计的 `head_sha` 也只认 40 位全等。审计之后又有提交就停、重审新的头；面板状态不影响判定；`run_review` 审查任务本身不算。
- 审查等级：任务 refs 里 `review_level`（缺省 medium）是声明等级，ship 按改动路径算实际等级（`actual_level`，只升不降）；实际为低（只改知识 / 文档 / 规划 / 配置值 / 白名单测试文件，细则见 `devloop/docs/runbooks/dispatch-for-executors.md` 审查等级“低”）不查独立审计，输出“低：免审（全量随批）”，全量随批跑；中、高照旧。远程 ship 不跑 git、算不了改动路径，仍要审计。
- 审查时 `get_task` 的 `changes`：`files` 最多 50 个（`files_total` 是总数）、`removed_tests` 每文件最多 30 个（`removed_tests_total` 是总数），拿不到送审分支时只给 `changes_note`。
- 审计简报的分级默认 `auto`，路径规则可配：`config/audit.json` 的 `deep_paths`（`{类别: [通配]}`，整体替换默认关键词）、`deep_paths_extra`（追加）、`ignore_paths`（替换默认忽略）。
- 审不审、怎么抽查见 `devloop/docs/kit-preferences.md`「审查与合并」；`audit-brief` 标“轻审查”的按那一条，`audit_gap` 不变。
- 试合：临时 worktree 里 `--no-ff` 合进最新 origin/main（踩坑走 origin/main 上的合并驱动），冲突就停、列文件；和最新 main 冲突时把已审过的任务自动退回（`changes_requested`），退回意见第一行以 `[合 main]` 开头：只合 main，不算审查轮数、不算返工率（所有者 2026-12-12 定）；分支上有派发方补的提交（作者不是执行端）时不退回、不写审计，停在“分支上有派发方的提交 <提交号>”，派发方自己合 main 后用 `--branch` 重新 ship（CLD-2433）。
- 全量（`config/ship.json` 的 `test`）：带对应 devhub 跑；环境只留白名单（PATH、语言、临时目录、代理 / CA、`DEVHUB_SRC`），HOME、`DEVLOOP_CONFIG_DIR`、`XDG_CACHE_HOME` 换成空目录，git 不读全局 / 系统配置；测试缓存经 `DEVLOOP_TEST_CACHE` 指到本机那份（和执行端验证共用钥匙池、`tests/run.py` 用时记录）。没过就停、列失败的测试文件、按基线、同一份白名单环境跑一次 `tests/run.py --changed` 的选测试比对（挂了却没被选中的报“相关测试没选中：<文件>”）和完整日志位置。“测过没有”只看按（合并树, devhub 提交, 测试命令, 配置）记在本机的那份通过记录，合并前后都一样。
- 通过后推 `merge/<任务号小写>`，输出“可以开 PR：merge/<id> → main”（`dry_run` 不推）。

**合并后（`merged`）**

- main 第一父链上从基线（全量已通过记录里第一条合并的第一个父提交）到最后一个合并之间只能有这批的提交，有别的（别处合的 PR、直接推的）就停、列出来、不跟着测试和发布；先合了它们就重新 ship 一遍、全量在上面重跑。
- 证明落到 main 的只有审过的代码：送审提交 = 最新一条独立审计通过的提交（实际为低的任务用合并提交的第二个父提交，即合并前推的分支头，旧审计不参与）；合并提交在 main 第一父链上、有两个父提交（squash / rebase 停）、送审提交在它里面、不在第一个父提交里；临时 worktree 里把第一个父提交和送审提交重新合一次（同一个踩坑合并驱动），树要和合并提交完全一样。合并时手改、`merge/<id>` 被改过 / 强推、审计之后又加了提交、分支被换掉都对不上：停，不跑全量、不关任务、不发 kit。
- 测过没有：对合并提交的树查通过记录，没有就在合并提交上跑一次全量，过了照常往下走（不看 `merge/<id>` 这个 ref 还在不在）。
- 派部署（在关任务前；服务端 / 面板改了才派，同一 devhub 提交已有部署任务不重派；`for_task` 默认被 ship 的任务）→ 关任务（带 `plan_step`；自记任务 done 带合并提交和 PR）→ kit（合并前后 `release.sh --build` 比对，内容变了才从合并提交发布）→ 不派金丝雀。vendored 客户端和 devhub 不一致时推 `vendor/devhub-<短号>` 等开 PR。只合了 devhub、没有 devloop 任务时只派部署，用法见 `dispatch-for-executors.md`「合并」。
- 所有者在面板「通过并合并」（repo-host 用 GitHub PR 的 merge commit 合、调 `task.merged` 记审计并置 done）后，派发方只跑 `ship --merged <任务号>=<合并提交>`：任务已是 done，跳过关任务，全量 / 部署 / 发 kit / 勾规划步骤照旧。
- `dry_run`：合并前不推分支，合并后不关任务、`release.sh --dry-run`、不派部署、不推 vendor 分支。

**批量（`batch` / `devctl ship --batch`）**

- `ship batch: [A, B, C]`：按顺序每个任务先过审计关，再叠进同一个临时 worktree（从最新 origin/main 起）；某个任务停了就停在它，输出“没进批：<任务>：原因”（冲突写清和前面哪个冲突），只批它前面的。整棵树跑一次全量，过了给每个任务推 `merge/<id>`（后一个叠在前一个上），按顺序开 PR、merge commit 合并。
- `ship batch: ["A=<PR>", "B=<PR>"]`：第一个合并之后 main 第一父链上只能有这批的合并；按 main 上从早到晚（不按写的顺序）逐个照单个 ship 核对，后一个的核对在前一个的合并结果上重新合；测过没有按最后一次合并提交的树查，没有就重跑一次；`devhub_merged` 只派一次部署 → 逐个关任务 → kit 批前 vs 最后一次合并比对、只发一次。
- 停在某个任务时，后面没看的逐个列出“没处理：B、C（在 A 之后，没往下看）”（JSON 的 `skipped`）。
- 批量时不带 `id`、`branch`、`commit`、`plan_step`、收尾四项（各任务用自己的）；单个 ship 就是只有一个任务的批量，走同一份代码。
- `ready: true, limit: N`（`devctl ship --ready`）：候选用 `devctl wip` 同一份选法（本人没结束的自记任务、已送审的派发任务，下一步 ready to ship / needs main merge），去掉提速实验；needs audit 的列进“没选”并写原因；按审计时间从早到晚取前 N 个走批量。会 `git fetch origin`。

## 验证门禁

验证命令要 macOS 也能跑：判断工作区干净用 `test -z "$(git status --porcelain)"`，不要用 `wc -l`。配了 `verify` 的任务，最近一次验证必须通过。确实只挂“main 上本来就挂、与本任务无关”的测试时，程序收尾用
`devctl task done <id> --waive-verify --reason "…"`：只豁免这一项，验收、交接、边界、已合 main 照查。`--force` 只留给人工事故恢复。

## 收尾前合 main（`devctl task done` / 程序收尾共用）

范围重叠的任务默认并行，冲突在收尾前解决（程序收尾来合，冲突时叫回执行者在原会话解决）：

```bash
git fetch origin && git merge origin/main
```

没冲突就直接收尾（派发方合并前用 `ship` 跑全量）；有冲突就在本会话里把代码和文档合到一致、重跑验证，交接写清解决了哪些冲突、怎么解决。

门禁（`lib/devctl/check.py` 的 `main_sync_problems`）：

- 分支不含 `origin/<默认分支>` → 拒绝；改动文件里有 `<<<<<<<` / `=======` / `>>>>>>>` 开头的行 → 拒绝并列出文件。
- `git fetch` 最多等 30 秒；拉取失败、没有 origin 只警告。只读 / 部署任务（没改文件）不查。
- 改动边界从“本任务自己改动的起点”算：程序收尾 done 用收尾合进来的那个 main 提交（`DEVCTL_MAIN_SYNCED`，须同时在本分支和 `origin/<默认分支>` 里，否则退回合并基），人工 done 用 `origin/<默认分支>` 与 HEAD 的合并基；上游文件不算越界。

## 规划文件与架构图

`devloop/plans/<名字>.md`（名字：字母、数字、中文、`-`、`_`）+ 同名 `.svg` 架构图；派发方写、提交到 main。桥推给面板「规划」页（内容变了才推，删了就删；文字 ≤32KB、图 ≤60KB），引用了某任务的那一步自动进它的简报（只读）。

- 状态只写 进行中 / 待开始 / 已搁置 / 已完成（面板按这个顺序排，已完成在最下面）；还没开工的写“待开始”。
- 步骤每行引用任务：只写任务号 = 本工作区，`工作区路径#任务号` = 别的项目，可写多个；没有任务的步骤可写 `- [x] 文字` 手动标完成。
- 结束钩子检查「## 参考」：状态 `进行中` / `待开始` 的规划没有这一节或内容为空 → 提醒一行“规划 X 缺“参考”一节：写参考了谁、借了什么”，同一份规划 24 小时内只提醒一次。
- 「步骤」前写「## 依赖与并行」：哪几步互不依赖、可以同时开，哪几步要等哪一步，每一步能改哪些文件；同时开的步骤文件不重叠，要共享的状态先拆开。拆之前过一遍：哪几步必须先做、哪些能并行、哪些共享状态要先拆、最小的安全拆法。（所有者 2026-11-29，参考 pstack）。有依赖的步骤在这里写“接口：”（函数签名、字段、格式），按接口同批并行派；只有要用前一步产物（如部署等代码合并）才填 depends_on（见 skills/dispatch-and-watch）。
- 每一步一行写全：做什么；改：文件；依赖：第 N 步（没有写“无”）；实测：具体场景 → 通过标准（如“删除在线设备 → 侧栏立刻不再列它”）。实测没做或没过，这一步不勾。“改：”后面只列文件（用“、”分隔），说明、行号、括号注释写在“改：”前面，各段之间用“；”隔开——程序按“改：”到下一个“；”数文件，说明混进去会被当成文件，达到大小阈值（`large_code_files`，默认 4 个）就拒派。步骤只写一行，不加子列表（子列表会被当成另一步）。在等本规划以外的事（别的规划的某一步、上线满一段时间、所有者拍板）写一格“等：<原因>”，能定日子就带“到 YYYY-MM-DD”，到日子自动重新算能派没派；本规划内的前后步骤仍写“依赖：”。
- 规划每一步就是一个任务的大小（见 `devloop/docs/kit-preferences.md`「派任务与并行」、C-016）。派任务带 `plan_step` 时，这一步超过大小阈值（和 C-016 判 large 同一组：项目配置 `large_code_files`，默认代码文件 ≥4 个；验收超过 3 条）、或有依赖没写接口直接拒派；确实不能拆，在步骤行写“不拆理由：<理由>”（到下一个“；”或行尾），写了理由只提醒、理由拼进任务 summary（同 `split_reason`），没写理由照旧拒派。已完成 / 已搁置的规划不查，没写“改：”的步骤不拦。
- 核对：`devctl plan list <规划名>` 看步骤和勾选；`devctl plan tick <规划名>#<序号> [--note <说明>]` 勾一步（只改本地文件、不提交；最后一步勾完自动移进 `plans/archive/` 并从 `plans/README.md` 删掉这一行）。
- 架构图：元素加 `data-step="N"`（可多个空格分隔）对应第 N 步，面板按进度着色并动起来；规划步骤变了同步改图；只涉及单个模块的画几个步骤框 + 箭头的流程图。画法：`viewBox` 宽 400、竖排（面板抽屉约 400px 宽，宽图会缩到看不清），字号 12 / 小字 10.5；只用基本图形和 fill/stroke 属性、不用 `<use>`，箭头只用 marker-start/end 且 marker 写 `markerUnits="userSpaceOnUse"`（否则箭头随线宽放大、盖住短线）；样式和脚本会被去掉。

模板：

```markdown
# 记忆页显示架构
状态：进行中
## 目标
所有者在面板上看到每个项目的方向文档和代码结构。
## 依赖与并行
- 第 1、2 步互不依赖，同时开：第 1 步只改 devloop 桥，第 2 步只改 devhub 面板。
- 接口：桥导出 `knowledge_snapshot(root: Path) -> dict`，返回 {"arch": 文本}；第 2 步只读这个返回值。
## 步骤
- 桥把 ARCHITECTURE.md 推进知识快照；改：lib/devbridge/knowledge.py；依赖：无；实测：改一行 ARCHITECTURE.md → 1 分钟内快照里是新内容（CLD-0101）
- 面板「记忆」页显示；改：src/devhub/view/js/60-memory.js；依赖：无（先用假数据）；实测：线上打开记忆页 → 看到第 1 步推上来的全文（/acme/devhub#CLD-0102）
## 已定的决定
- 只读展示，原文 textContent，不渲染 HTML。
```

## 规划步骤自动勾（`close_task` / `track_done`）

带显式 `plan_step`（ship 自动带出的也算）关闭时，把规划里那一步改成 `- [x]`（从任务关联带出的步骤只核对、不勾），提交规划及其同名 `.svg`、`plans/README.md`（归档时；提交信息“规划 <名>：勾第 n 步（<任务号>）”），随下次 PR 合并；
全部勾完把状态行改成“已完成（日期）”。步骤按面板的数法：所有“步骤”节的每个列表项一步；找不到文件、序号越界、已勾只提示。

## 仍会拦的

- `close_task` 没有 approved 审计；`dispatch_task` 缺 title / plan / acceptance / scope / verify（命令任务 `run_command` 只要 title / assignee / verify）；`size: "large"` 没有存在的 `plan_step`
  （规划缺同名 `.svg`、普通任务的 `plan_step` 写错只提醒）。
- `dispatch_task` / `amend_task` 的字段超 devhub 上限（title 200、summary 500、plan / acceptance / verify 每条 800 且最多 20 条、scope 每条 200）：签名前直接拒，报字段和实测字数。
- `devctl check` 的错误与警告分级见 `PROTOCOL.md`“恢复”。
- 删掉了基线已有的测试（`test*.py` 里的 `def test_` 或整个测试文件），而任务 scope 没有明确写出该测试文件：`task done` 拒绝并列出文件与测试名（`auto_scope` 的 `tests/` 不算授权）；scope 写明该文件就放行。
- 交接文件里有像密钥/令牌的内容：`task handoff` 与 `task done` 都拒（绕过 handoff 直接写 `state/handoffs/` 也拦）。

## 自记任务（track）与钩子

- `status` = todo / doing / review / blocked / done / cancelled；review = 交独立审计（面板“待确认”）：只能从 doing 来，审计要改回 doing，通过并合并后 done；不进 `pending` 的送审队列，列在 `self_in_progress` 里标“独立审计中”，自动进度和久没进度提醒都跳过它。
- 自动进度：doing 的任务是本机“当前工作”，之后派任务、审计、关闭、定时任务、通知所有者，以及本机 git 的合并 / 推送 / 提交都自动追加一条（执行端的 `task/*`、`dev/*` 分支不算）。MCP 每 5 分钟查一次并 fetch；`devloop/bin/hub track-check` 也查、不 fetch（Claude Code 在 `.claude/settings.json` 里当结束钩子调用）。没有进行中的自记任务时不记，结果带 `hint`（待开始、卡住的不记），钩子只提示、不拦。
- `until`：填关联任务号，全部 done 后自动完成（有取消的只提醒）；同步写进 devhub 任务的 `depends_on`，面板卡片显示“等 CLD-xxxx”（`[]` 清掉；`dispatch_task` 的 `for_task` 也同步）；自动完成前也走同一个 `closeout.check`（四项按任务推断），不通过就不关、把缺项记进任务进度（同一缺项只记一次），补齐后再自动完成。
- `branch`：关联分支（数组或逗号分隔；只剥 `origin/` 前缀）；同一分支只关联一个没结束的任务、后关联的覆盖；任务结束解除（在面板或别处结束的下次检测时解除，活动改记到当前工作）。分支上的提交、合并进主干、推送记到该任务（合并按 reflog 或合并标题里的分支名认：squash / rebase 合并的标题不带分支名，记到当前工作）。钩子还会给分支上有没记过的新提交的进行中任务补记一条（按提交哈希去重；rebase / amend / force-push 改写过的算新提交、会补记一次；分支头和关联都没变就不连 devhub）。
- `plan`：`- `、`* `、`1. `、`1) `、`[ ] ` 开头的顶层行各算一步（缩进的子项并进上一步，第一个记号前以冒号结尾的引导语丢掉）；更新时传 plan 替换计划（自记任务才同步到 devhub，面板抽屉跟着变；派出后又拿回来做的任务（review 为空）只记本机并提示面板不变；devhub 拒绝时只记 warning，本机照旧更新、卡片“第 n/m 步”按新计划）；新建时计划里没有审查 / 审阅 / 合并 / 上线 / 部署 / 发布 / PR / CR 类步骤，末尾自动补“审查并合并上线”（`no_ship_steps: true` 不补）。
- `plan_file`：关联规划文件（可带 `plans/` 前缀和 `.md`、不带 `#`）：步骤和当前步以规划为准（已勾数 = 当前步），手写的 `plan` 忽略；之后每次 track 都重读，步骤或勾选变了才同步一条 `[n/m]` 进度，只勾选变了不重发计划（首次关联或步骤文字变了才同步 devhub）；文件不存在直接报错。
- `plan_step`：关联规划步骤（`<规划名>#1` = `plans/<规划名>.md` 第 1 步，可多个；只在 `plans/` 里找，归档后找不到、只提醒不勾）；`track_done` 时自动勾。
- 已结束的任务写 note / step 不改状态（带了 status 但没 `reopen: true` 就忽略 status、返回 warning；重开后规划步骤关联重新等 done）。10 分钟没记进度的提醒见下“结束钩子”。

## 结束钩子 `hub track-check`

只拦三项：送审超过 10 分钟还没审计、本轮最后一条派发方回复提到“之后要做”却没调过 `track` / `track_done`、回复把现状说成“按设计 / 有意的 / 设计如此 / by design / deliberate”却没给出处（同一回复只拦一次）→ 退出 2。其余只打印一行提示、退出 0：git 有活动但没有进行中的自记任务、
关联任务（`until`）、部署记到最后一步还是 doing、规划没人跟（进行中、有没勾的步骤、没有未结束任务关联）、久没记进度（10 分钟；只算进行中（doing）的自记任务，置 todo / blocked 后移出当前工作；任何自动进度都重置计时，和工具结果共用节流，合计只提醒一次）。
承诺看 `transcript_path` 里本轮最后一条 `assistant` 文字块（`message.role=assistant`）；“这轮调过 `track` / `track_done`”看最后一条真正的用户输入（非 tool_result、非 isMeta）之后的 `tool_use`。超时、出错、读不到 transcript 放行。
“按设计的出处”看同一段文字，先去掉 ``` 代码块和 `行内代码`：出处要和说法在同一句（按 `。！？；`、换行和英文 `. ! ? ;` 切句；紧接的下一句整个就是出处也算），同一句要有 ADR 编号、所有者日期、`DSC-` / `CLD-` 编号、7–40 位十六进制提交号，或写了“没找到依据”才放行——回复别处话题里的任务号、提交号不算。英文说法认 `intentional(ly)` / `deliberate(ly)` / `on purpose` / `as designed`（忽略大小写）。否则提示“按设计 / 有意的要带出处（所有者日期、ADR、提交号、决定编号），找不到就说没找到依据，只是现状”。

## 执行端钩子 `hub progress-check`

不再安装（CLD-1912）：claude 执行端带 `--setting-sources user` 不读项目钩子（CLD-0726），派发方会话里它什么都不做。
`hub progress-check --hook` 保留为空操作（退出 0、不输出），已装仓库 `.claude/settings.json` 里的引用不报错。
