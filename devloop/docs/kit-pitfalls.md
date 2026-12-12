# 框架共享踩坑

> 这份文件由框架源仓库发布时生成：把标了 share: kit 的踩坑随 kit 发给所有项目。
> 升级时整份替换，项目里只读；要改就回框架源仓库改（devctl pitfall update），别在这里改。

## K-136 shell 命令写法三坑
- module: global
- tags: shell,bash,zsh,引号,进程
- kinds: code,ops
- symptom: 双引号参数里的反引号被当命令执行；zsh 里 `$名字` 后紧跟中文，变量名被吞；通配符没匹配到整条中断；`kill -0 -PGID` 把信号打到自己所在的进程组。
- cause: 双引号里反引号做命令替换；zsh 把中文算进变量名、没匹配到的通配符默认报错；kill 把 `-0 -PGID` 解析成信号加自身进程组。
- fix: 含反引号用单引号或 `<<'EOF'`；变量一律 `${名字}`；多步命令写成脚本用 bash 跑、脚本里 `shopt -s nullglob`；发信号写 `kill -- -PGID`，只读核对用 `pgrep -g`，先核对组成员，有常驻进程就不按组停。
- guard: 命令里有反引号、中文、通配符时先写进脚本文件再用 bash 执行。

## K-137 执行端沙箱限制
- module: global
- tags: sandbox,沙箱,权限,devctl
- kinds: code,ops,curator
- symptom: 写家目录、`git config --global`、sudo、ps、再起一层沙箱时报 Operation not permitted；devctl 写记忆报 `state/.lock` PermissionError。
- cause: 执行者会话的 bash 沙箱是客户端的，只允许写本次工作目录，家目录、主仓库 state、系统能力都被拒；命令任务是桥的沙箱（本仓库配置），已放开读 ~/.devloop/logs。
- fix: 只改工作目录里的文件；家目录配置改走桥读的仓库配置（devloop/config/network.json）；装工具、看进程的交所有者在终端做（命令任务里 ps 也被拒、pgrep 未测通：CLD-2298 的 PS_FAILED / PGREP_FAILED），或 blocked 写明缺什么；桥日志派发方用命令任务跑 `grep -h 主循环 ~/.devloop/logs/*/task.log` 或 `tail -n 40 ~/.devloop/logs/*/task.log`（CLD-2321 实测可读）；devctl 改记忆加 `--root "$PWD/devloop"`（绝对路径），`lean done` 不加 `--root`；常驻进程只用 devloop install（launchd）或终端起；codex 用可写 CODEX_HOME（软链 config.toml/auth.json，不读内容）加 --dangerously-bypass-approvals-and-sandbox；traceroute 改 ping -m TTL 逐跳；devctl 确实写不了时按原格式直接编辑 knowledge/PITFALLS.md（字段单行、更新 updated）再跑 devctl check。
- guard: 报 Operation not permitted 就停，不换着法子重试；命令任务查桥日志用 grep / tail，看进程 ps 被拒、pgrep 未测通，仍交所有者终端。

## K-138 devctl 路径一律给绝对路径
- module: global
- tags: devctl,路径,root
- kinds: code,curator
- symptom: `--root devloop` 报找不到项目；`devctl outline lib/x.py` 找不到文件或解析到外层同名文件。
- cause: 启动器已把根固定在 `devloop/`，相对 `--root` 变成 devloop/devloop；outline 等的相对路径按外层调用目录（DEVCTL_INVOKE_CWD）算，不是当前目录。
- fix: 不加 `--root`，要加给绝对路径；传给 devctl 的文件路径一律绝对路径。
- guard: 看到 devloop/devloop 或“找不到文件”先查是不是相对路径。

## K-139 git 别依赖展示格式和临时引用
- module: devloop/tests,devloop/lib/devbridge
- tags: git,fetch,测试
- kinds: code,ops
- symptom: 按 `git branch --list` 比对多出 `* main` 而失败；一次 fetch 多个分支后 FETCH_HEAD 是另一个分支。
- cause: branch 的显示格式随配置和当前分支变；FETCH_HEAD 多分支时顺序不固定。
- fix: 比对用 git for-each-ref --format=%(refname:short) 这类底层命令；取分支用 origin/<分支> 或提交号；目标分支/提交 fetch 报 not our ref 时先 git ls-remote 核对 origin，确实没有就交回派发方重推或给可取的提交号，不用本地过期跟踪 ref；换文件后用 git hash-object <文件> 对比 git rev-parse <提交>:<路径> 核对内容
- guard: 脚本和测试里不解析 git 给人看的输出。

## K-140 Python 测试三坑
- module: devloop/lib/devbridge,devloop/tests
- tags: test,测试,mock,thread,subprocess
- kinds: code
- symptom: mock 了却真调用外部命令；负载高时偶发 `NoneType has no attribute join`；读子进程输出漏行、固定 sleep 偶发失败。
- cause: patch 只打在定义名字的模块；后台线程结束时把共享属性置空；子进程输出有缓冲。
- fix: patch 打在每个查找这个名字的模块并断言真实命令没被调用；线程对象先存本地变量再 join；子进程环境加 `PYTHONUNBUFFERED=1`，等可观测状态（文件、消息、进程状态），不用固定 sleep。
- guard: 单跑过、全量或高负载偶发失败的，按这三条逐一排查。

## K-141 任务范围漏掉被波及的文件
- module: devloop/lib/devbridge,devloop/tests
- tags: scope,范围,grep,测试
- kinds: code,dispatch
- symptom: 只改了主文件和主测试，另一个测试文件锁着旧行为而失败；计划点名的文件不在范围里，照做就越界。
- cause: 没全仓搜被改的函数、消息、命令名，漏了锁旧行为的测试和其他调用方。
- fix: 开工前全仓 grep 被改的函数名、消息前缀、写死的命令表；改命令的必填参数或输出字段时，同样 grep 其它测试文件里的调用点；删接口或去参数时同时 grep 客户端副本和 mock 调用点；范围外的代码文件停下交回派发方；测试、文档目录（policy auto_scope）自动在范围内，改已有的直接改，删已有测试才要 scope 写明
- guard: 派任务和开工都按 grep 结果定范围，不凭印象挑文件。

## K-157 桥主循环某步阻塞约 10 分钟，收尾和领任务一起停
- module: devloop/lib/devbridge
- tags: 桥,主循环,性能,收尾
- kinds: dispatch,ops
- symptom: 执行者已结束后桥记退出从 6 秒涨到 685 秒（02:49 起），期间收尾和领任务一起停；所有者 ps 显示无残留进程，主循环停约 10 分钟后几秒内开工三个任务（CLD-2259～2266）。
- cause: 桥主循环串行，某一步卡住时整轮不转：收尾在等、新任务也领不了，看起来像执行端慢。
- fix: 先按步计时定位（CLD-2275），根治是改架构：devhub 事件自带完整内容、桥主循环不回查不对账不扫表（规划 devloop/plans/事件自带内容.md，CLD-2364～2371）；复测派出→关闭 2.1–2.4 分。复盘见 devloop/docs/reports/2026-12-12-任务变慢.md。
- guard: “执行者已结束”到“执行者进程已退出”的间隔异常变大时，先量桥主循环当前步耗时，不先怀疑执行端或网络。
- trace: 对比三路统计：会话结束到桥记退出中位 6 秒→685 秒，同时 ps 无残留进程、主循环停约 10 分钟后连开三个任务；若执行端慢，ps 里应能见到进程，故排除执行端。

## K-159 桥重启后的启动同步按全部任务核对，一次几分钟
- module: devloop/lib/devbridge
- tags: 桥,启动同步,性能
- kinds: ops
- symptom: 桥每次自动更新重启后，启动同步 164–312.7 秒，期间不领任务、不收尾（12-12 20:32 一次 312.7 秒，其中旧副本 307.1 秒）。
- cause: 启动同步沿用“全部任务都核对一遍”：关联核对对 1838 个任务逐个查；旧副本只要有一个没记录的副本就翻 devhub 全部已关闭任务（每页 50）。
- fix: 只核对开着的任务（CLD-2383）；旧副本逐个副本查一次当前状态（CLD-2392）；汇总行带各子步骤用时和远程次数。改后 3.1–8.1 秒。
- guard: 启动同步汇总行某个子步骤占大头或远程次数和任务总数同量级，就是又在全量核对；只对开着的 / 本机有副本的做。
- trace: 汇总行“关联核对 0.0（远程 0 次）、旧副本 307.1”直接定位到旧副本；副本只有 6 个却 307 秒，说明在翻整张已关闭列表。

## K-160 派发方 MCP 调用工作区名少前导斜杠，签名验不过
- module: devloop/lib/devmcp
- tags: 签名,派发,工作区
- kinds: dispatch
- symptom: 命令任务和留言被执行端拒收（“签名不对”），任务像是没人领；派发方误判成沟通线吞事件。
- cause: devsig 签的是原样的 workspace，devhub 存的是 /acme/devloop；派发方写成 acme/devloop，执行端按 devhub 的写法验签不通过。桥已在上报线程 THR-0555 报过，派发方没看。
- fix: MCP 签名前统一成 devhub 规范写法（canonical_workspace，CLD-2384）；派发方 workspace 一律写带前导斜杠的全名。
- guard: 执行端“不领 / 没反应”先看桥的上报线程和 task.log 里的拒收原因，再判断是不是派发方这边的问题。
- trace: 所有者 grep talk.log“沟通线不处理任务事件”为 0 条，task.log 里 CLD-2381 被任务线以签名不对拒收，推翻了“沟通线吞事件”的推断。

## K-161 返工接原会话：测试用假 devctl，测不出持有者约束
- module: devloop/lib/devbridge
- tags: 返工,会话,测试
- kinds: dispatch,ops
- symptom: 返工重开原本地任务后开工行写“接原会话”，执行者却立刻退出（“当前状态 in_progress（持有者 无），不能由 lead 继续执行”），收尾两次没过置 blocked。
- cause: task done 时释放持有者；review→in_progress 沿用原持有者（空）；devctl loop --task 只续跑自己持有的任务。桥的单测用假 devctl，测不到这条约束。
- fix: devctl 在 review→in_progress 且无持有者时由改状态的 agent 接回并续租（PR #1277）；之后 CLD-2411、CLD-2418 实测接原会话、延续第 2 次。
- guard: 改桥 ↔ devctl 交接的流程（重开、续跑、收尾）时，合并后在执行端真跑一轮（故意返工一次）再算完成。
- trace: CLD-2407 桥日志 21:43:13 开工行“接原会话”后紧跟 devctl 拒跑报错，定位到持有者为空。
