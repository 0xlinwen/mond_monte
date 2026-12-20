---
name: remote-sign
description: 远程派发接口（https://ws.lin-wen.com/mcp）的写工具返回 need_signature（62 没开服务器代签）时用：两步签名，签前核对待签内容。开了服务器代签时写工具一次就完成，不用本技能。
---

# Skill: remote-sign

## 步骤
1. **第一步：不带签名调用**。会话里的 MCP 工具来自远程连接器（`devstack mcp --http`）；要两步签名的写工具/action：`dispatch_task`、`command(action="run")`、`task_manage(action="amend"|"reset_branch")`、`review(action="record"|"spawn")`、`message(action="post")`、`schedule(action="create")`、`remote_config`、`ship`；只读工具/action（`batch`、`wait_event`、`tasks(pending|list|get)`、`review(brief)`、`message(read)`、`command(output)`、`schedule(list)`、`owner(decisions)`、`discussion(get|list)`、`note(get|board|list|books)`、`memory_context`、`peek`）一步返回，不用本技能。工具返回 `need_signature`、`ts`（整数）、`sign_payload`（待签内容原文，可读 JSON；要签多处时是列表）、一行 `summary` 和 `how`（签名做法提示）。此时什么都没提交。
2. **核对**：逐项对照自己要做的事看 `sign_payload` 原文（不是只看 summary）：工作区、任务号、指派对象、标题、范围（scope）、验证命令、合并的分支头（40 位）。有一项对不上就停：不签，报告所有者（可能是服务器被改）。
3. **签名**：每段待签内容各签一次（列表按顺序）：
   ```bash
   printf %s "$payload" | openssl dgst -sha256 -sign <(printf %s "$DEVSTACK_SIGNING_KEY" | base64 -d) | base64 -w0
   ```
   - `$payload` 原样放待签内容（不改空白、不加换行）；用变量或 heredoc 传，不在命令行里拼私钥。
   - 私钥只经管道：不写文件、不 echo、不进对话和任务；命令输出里只有签名。
4. **第二步：带同样参数 + `ts`（原样整数）+ `signature`（多处时按同样顺序的列表）再调**。参数和第一步必须一字不差；服务器按参数重算待签内容，改过参数签名会在执行端验不过。`ts` 超过 10 分钟要从第一步重来。
5. 合并（ship）：第二步发出的是【合并任务】，由 62 上的 repo-host 验签后合并；直接看返回的 `receipt` / `ok` / `result`（`ok` 为 true 即合上，`fail` 原因见 `receipt`），`result` 是“回执还没到”时查 `tasks(action="get")` 的 `merge_commit`，别重复发同一条合并任务，再按 closeout-gates 收尾。

## 判据
- 每次签名前都核对过 `sign_payload` 原文的关键字段。
- 会话输出、任务、日志里没有出现私钥。
- 两步之间参数没变；签名列表和待签列表一一对应。

## 失败
- 待签内容和预期不符：不签，`owner(action="notify")` 报告原文差异。
- openssl 报错（私钥读不出）：说明环境变量 `DEVSTACK_SIGNING_KEY` 缺失或不对，报告所有者，不找别的私钥。
- 第二步被拒（签名不对 / ts 过期）：从第一步重来一次；还不行停下报告。
- 第二步超时、不确定提交没提交：先用 `tasks(action="get")` / `tasks(action="list")` 查有没有建出来，再决定是否重来（同样的第二步再调一次会再建一个）。
