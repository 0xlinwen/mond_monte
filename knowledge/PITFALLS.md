# 踩坑记录 PITFALLS

> 由 `devstack pitfall add` 追加；字段值必须单行。ID 删除后不复用。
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

## P-009 Bash 双引号里的反引号会触发命令替换
- module: global
- tags: shell,bash
- symptom: 用 --cause "模式 `*.json` 只匹配一层" 写记录，结果反引号里的内容被替换为空，stderr 报 No such file or directory。
- cause: 双引号内反引号被 shell 当作命令替换执行。
- fix: 含反引号的参数改用单引号；必须双引号时转义 \`；复杂内容用 quoted heredoc。
- guard: 写含反引号的命令/记录前先 echo 预览；CI 检查记录里的空字段。
- task:
- author: lead
- date: 2026-11-15

## P-010 新推送的规划未同步到派发镜像就调用 dispatch_task
- module: dispatch
- status: active
- kinds: ops,dispatch
- tags: 派发,plan,mirror,devstack
- symptom: git push 新规划后立即 dispatch_task，报 plan_step 校验失败：找不到规划文件 plans/<name>.md（C-016）；等镜像同步后同参数重试才成功创建单个任务。
- cause: dispatch_task 的 plan_step 校验读取服务端仓库镜像（devhub-repos），devstack-repohost 约每 55-60 秒才 fetch origin；刚 push 的新规划尚未进入镜像。
- fix: 推送新规划后先等服务端镜像 HEAD 追上本地 HEAD（通常 <=60 秒）再调用 dispatch_task；若已在任务创建前报找不到规划，只等镜像同步再重试一次，避免盲目重复提交。
- guard: 推送新规划后先检查服务端镜像 HEAD；这是派发端与服务端镜像的时序竞态，需在 dispatch 前预检（或由 devstack 在校验前同步/重试）。
- updated: 2026-12-22
- checked: 2026-12-22
- where: repo
