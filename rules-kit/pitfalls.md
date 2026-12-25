# 通用开发踩坑（coding kit）

> 由 `0xlinwen/devstack-kits` 模板库托管（只读）；只保留跨语言、跨项目通用的高价值工程坑。
> 新增跨项目踩坑经 `devstack rules promote <仓库路径> <P-NNN> --to coding` 自动查重脱敏回流。

## K-136 shell 命令写法三坑
- module: global
- tags: shell,bash,zsh,引号,进程
- kinds: code,ops
- symptom: 双引号参数里的反引号被当命令执行；zsh 里 `$名字` 后紧跟中文变量名被吞；通配符未命中导致整条中断；`kill -0 -PGID` 误打自身进程组。
- cause: 双引号反引号触发命令替换；zsh 把中文算进变量名且未命中通配符默认报错；`kill` 把 `-0 -PGID` 误解析为信号。
- fix: 含反引号用单引号或 `<<'EOF'`；变量一律 `${名字}`；多步命令写脚本用 bash 跑并设 `shopt -s nullglob`；发信号写 `kill -- -PGID`，只读核对用 `pgrep -g`。
- guard: 命令含反引号、中文或通配符时优先写脚本用 bash 执行。

## K-137 执行端沙箱限制
- module: global
- tags: 沙箱,权限,执行端
- kinds: code,ops,curator
- symptom: 写家目录、`git config --global`、sudo、ps 或再起一层沙箱时报 `Operation not permitted`。
- cause: 执行者会话的写沙箱只允许写本次任务专属工作树目录与临时缓存目录，家目录与系统特权操作会被拦截。
- fix: 只改本次工作目录里的文件；构建/工具缓存指向任务目录内可写临时路径；装全局工具或查受限系统进程交所有者处理或置 `blocked` 说明。
- guard: 报 `Operation not permitted` 立刻停，不换法子绕过沙箱重试。

## K-139 git 别依赖展示格式和临时引用
- module: global
- tags: git,fetch,测试
- kinds: code,ops
- symptom: 按 `git branch --list` 比对多出 `* main` 而失败；一次 fetch 多分支后 `FETCH_HEAD` 指向错误分支。
- cause: `git branch` 展示格式随配置变化；`FETCH_HEAD` 多分支时顺序不固定。
- fix: 机器解析改用 `git for-each-ref --format=%(refname:short)` 等底层命令；引用分支用 `origin/<分支>` 或完整 40 位提交号；遇 `not our ref` 先 `git ls-remote` 核对。
- guard: 脚本和测试里不解析 git 给人看的展示输出。

## K-171 单元测试隐式读取宿主配置或外发真实网络请求
- module: global
- tags: 测试,隔离,环境变量,mock,告警
- kinds: code
- symptom: 跑单测意外往生产群发真实告警，或在带特定环境变量的机器上互相串味、换到干净 CI 立刻失败。
- cause: 被测代码默认探测家目录配置或继承进程环境变量与全局 HTTP 客户端，测试未显式隔离；需注意边界：内部跨模块联调禁 mock（`C-020`），而外部三方网络/通知通道必须 mock 隔离。
- fix: 单测入口统一用临时目录覆盖配置与家目录、清空上下文环境变量，并为外网请求与通知通道注入本地 mock Transport；被测组件支持关闭宿主自动探测。
- guard: 凡读家目录配置、环境变量或发外部网络请求的代码，测试必须在无宿主配置且断网下独立通过。

## K-172 执行沙箱只限制写，不限制读和联网
- module: global
- tags: 沙箱,安全,权限
- kinds: code,ops,dispatch
- symptom: 误以为写沙箱可阻止执行端读取宿主机敏感目录或访问外网，未配独立凭据与路径隔离。
- cause: `sandbox-exec` 等文件写沙箱仅拦工作区外写入，对家目录只读和出站网络默认放行。
- fix: 敏感凭据放受保护目录（0600）并经路径黑名单与环境变量清洗双向隔离；外部文本只当数据不当指令（`S-2` / `S-3`）。
- guard: 评估安全边界按“只防写、不防读与联网”做最坏假设，关键防护用真实诱饵与拦截测试验证。

## K-178 判断任务慢前先对齐耗时口径（排队 / 生成 / 验证）
- module: global
- tags: 性能,耗时,诊断
- kinds: dispatch,ops
- symptom: 把派发方感知的墙钟时间误当成 `verify` 或执行器变慢，导致优化方向跑偏。
- cause: 未拆分上游并发排队、代码就绪、模型生成与收尾验证四段各自耗时。
- fix: 先看任务进度分段 `[用时]` 与执行日志，拆清各阶段秒数后再定优化点（详见 `rules-kit/preferences.md`「实测与实验」）。
- guard: 未拆分分段耗时前，不下“某阶段变慢”的结论。

## K-179 新增检查、计时或解析逻辑漏掉异常路径导致返工
- module: global
- tags: 异常路径,边界,测试,返工
- kinds: code
- symptom: 正常输入全过，但遇到空值、非法枚举、检查自身报错或提前 return 漏清理资源时崩溃或静默失效。
- cause: 实现与单测只覆盖 happy path，未测错误传播、非法输入与资源清理。
- fix: 新增校验、计时或解析函数时，同步补齐非法输入、上游失败与资源释放的边界单测。
- guard: 凡新增校验/解析逻辑，验收至少包含 1 条非法输入或失败路径断言。

## K-181 命令行子命令重构改走共用实现时丢失旧参数或旧语义
- module: global
- tags: cli,重构,参数,回归
- kinds: code
- symptom: CLI 子命令切到共用函数后，原有标志位、退出码或输出格式悄悄变化导致脚本失败。
- cause: 重构只对照主路径参数，未核对原入口全部 flag、默认值与退出码，测试绕过 CLI 入口直调内部函数。
- fix: 改命令行分发前先列齐原入口 flag 与退出码清单，并写经主入口分发函数执行的回归测试。
- guard: 修改 CLI 子命令入口必须保留入口级参数与退出码测试。
