# 框架共享约束

> 这份文件由框架源仓库发布时生成：把标了 share: kit 的约束随 kit 发给所有项目。
> 升级时整份替换，项目里只读；要改就回框架源仓库改（devctl constraint update），别在这里改。

## C-001 状态只经工具写
- scope: global
- severity: hard
- rule: 任务状态只经 devctl / MCP 工具写；以 devhub 为准，本机 `state/` 是缓存；对话、终端、`/tmp` 不算数。桥重建缓存时 `restore_fields`、`restore_verify` 直接写任务文件是例外，见 `ARCHITECTURE.md`。

## C-003 关闭必须过门禁
- scope: global
- severity: hard
- rule: `done` 前过门禁（执行者的任务由程序收尾过；链路与门禁见 `PROTOCOL.md`「循环」「门禁（done）」）；看到的异常都写进交接（执行者用 `lean done --anomaly` 写进 summary.json），只做不说不允许。

## C-004 不手改生成物
- scope: global
- severity: hard
- rule: 生成物（看板、简报）不手改；路径和重建命令见 `PROTOCOL.md`。

## C-005 每个任务至少一条可执行验证
- scope: global
- severity: soft
- rule: 配置 `verify`；无法自动验证时在交接写明人工步骤与风险。

## C-006 重复踩坑必须沉淀
- scope: global
- severity: hard
- rule: 同一现象第二次必须 `devctl pitfall add`，含根因与防再犯。

## C-007 门禁豁免必须留痕
- scope: global
- severity: hard
- rule: 关闭和豁免门禁时 `task done --force`、`--waive-acceptance`、`--waive-verify` 必须带 `--reason`，写原因、批准人、补偿措施；`--waive-verify` 只豁免最近一次验证没过一项。

## C-010 密钥与运行期数据不入库
- scope: global
- severity: hard
- rule: 密钥、令牌、数据库、验证日志只在本机或服务器数据目录（0600），不提交、不进对话、不进简报。

## C-012 范围与方向由派发方定
- scope: global
- severity: hard
- rule: 任务 scope、`ARCHITECTURE.md`、受保护路径、规则与框架只由人或派发方改；执行者只改 scope 内的路径与自己的任务 / 交接，跨范围先拆任务。测试与文档目录（策略 auto_scope）自动在范围内，受保护路径仍要明确授权；删掉基线已有的测试例外，要 scope 明写那个测试文件。

## C-013 卡住就停，不猜着做完
- scope: global
- severity: hard
- rule: 需要越界、验收有歧义或与方向冲突、要做的和 ARCHITECTURE.md 冲突（写明哪一句）、同一问题两种办法都失败时，立刻 blocked 并写清原因；不绕开架构硬做，也不悄悄按旧架构改窄。

## C-014 文档跟着代码走
- scope: global
- severity: hard
- rule: 改动让文档（README、手册、ARCHITECTURE、AGENTS 入口、模板）与代码对不上时，同一个任务里改齐再送审；派发方把要跟着改的文档列进 scope，不在 scope 里的由执行者写进交接“后续”（哪份文档哪句话；精简模式用 `lean done --anomaly` 写进 summary.json），派发方合并前补齐。

## C-016 大块工作先写规划，短小修复直接派任务
- scope: global
- severity: hard
- rule: 要拆成多个任务、新增模块或功能、跨仓库的工作，先写规划 `devloop/plans/<名字>.md` + 同名架构图再动手，规划里能派的步骤按派发方规则第 11 条一次全部派出（有依赖的带 depends_on）；单点修复、小调整直接做。算不算大块按客观指标判（动到的模块数、代码文件数），不靠自报，只能往大判。规划完成后同步更新 `ARCHITECTURE.md` 的现状与下一步；缺同名 `.svg`、没同步 `ARCHITECTURE.md` 只提醒。

## C-017 动手前先查现有实现
- scope: global
- severity: hard
- rule: 动手实现前先确认这个功能是否已经存在：任务或简报“本任务的代码位置”已写明文件和函数的，先读这些直接动手；没写或不够，再按 devloop/architecture.json → devloop/ARCHITECTURE.md → 关键词搜代码 的顺序找，不要全仓库摸底。已有就在原处改，不另写一套；交接里写一句查过哪里。界面：派任务和实现前列出要复用的现有组件（文件:函数，如列、卡片、抽屉、⋯菜单、确认框、切换器、「＋ 新建」菜单、搜索、data-tip、cacheView），实现回报盘点表（复用 / 抽公共 / 新写及理由）；后端：现有接口加一个字段或一个判断能做到的，在原接口上扩，不新开一套动作或表。

## C-018 审查最多两轮，之后交所有者定
- scope: global
- severity: hard
- rule: 同一件事（一个任务、一份规划、派发方自己的一个改动）的独立审查最多两轮，改完重审也算一轮，不按提交号重新计数；第二轮只核对第一轮列出的问题，不扩大范围。两轮后还有问题，不开第三轮，主动告诉所有者，信息给够让所有者能判断：每条问题是什么、多严重、不改会怎样、建议（现在改 / 不改 / 留作后续）。所有者定了再动。
