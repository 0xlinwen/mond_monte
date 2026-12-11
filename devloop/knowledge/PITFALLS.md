# 踩坑记录 PITFALLS

> 由 `devctl pitfall add` 追加；字段值必须单行。ID 删除后不复用。
> 写什么：可复现的现象 + 根因 + 处理 + 防再犯措施。只记半年后还成立、会改变以后做法的；一次性的情况、环境噪音不记；条目里不写会变的细节（提交号、版本号、数量）。
> 防再犯（guard）按层级选，越靠前越好：① 改代码结构让它不可能发生 ② lint / 门禁 ③ 测试 ④ 文字提醒（最后才用，写明为什么前三层做不到）。新加的检查要先证明能拦住当初那次真实的错；有了检查的踩坑 retire。

## P-003 含中文/空格的路径在 shell 里必须加引号
- module: global
- tags: shell, path
- symptom: `cd /Users/me/My Projects/应用` 之类的命令被拆词，后续命令在错误目录执行或报 No such file。
- cause: shell 按空白分词；中文本身不触发分词，但目录名常带空格（Desktop/Application Support）。
- fix: 所有路径变量与字面量加双引号；脚本里用 `"${VAR:?}"` 防未设置。
- guard: 脚本模板统一加引号；CI 用路径含空格/中文的夹具。
- task:
- author: lead
- date: 2026-11-14

## P-004 任务 frontmatter 值只能是单行
- module: global
- tags: devctl, frontmatter
- symptom: 手工在 frontmatter 写多行 YAML（`|`、缩进列表）后，`devctl` 报“不支持嵌套”或解析值错乱。
- cause: devctl 用自研 YAML 子集解析 frontmatter，只接受单行标量与单行 JSON 数组/对象，故意不支持完整 YAML。
- fix: 数组写成 `["a", "b"]`；长文本写进正文对应章节；需要结构化数据时放 docs/ 下的 JSON。
- guard: `devctl check` 解析失败会直接报错；模板只示范合法写法。
- task:
- author: lead
- date: 2026-11-14

## P-005 手改看板会制造“状态丢失”的假象
- module: global
- tags: devctl, status, generated
- symptom: 手工把任务改成 done 并编辑 STATUS.md，下一次任何 devctl 命令后看板恢复原样，误以为状态被回滚。
- cause: STATUS.md/board.json 是每次写操作后由任务文件重新生成的派生产物。
- fix: 只改 `state/tasks/` 源文件（经 devctl），看板会自动更新；异常时 `devctl status --write` 重建。
- guard: 看板顶部标注“自动生成，勿手改”（已内置）。
- task:
- author: lead
- date: 2026-11-14

## P-009 Bash 双引号里的反引号会触发命令替换

- module: global
- tags: shell,bash
- symptom: 用 --cause "模式 `*.json` 只匹配一层" 写记录，结果反引号里的内容被替换为空，stderr 报 No such file or directory。
- cause: 双引号内反引号被 shell 当作命令替换执行。
- fix: 含反引号的参数改用单引号；必须双引号时转义 \\`；复杂内容用 quoted heredoc。
- guard: 写含反引号的命令/记录前先 echo 预览；CI 检查记录里的空字段。
- task: 
- author: lead
- date: 2026-11-15
