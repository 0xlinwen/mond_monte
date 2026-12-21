---
name: remote-sign
description: 远程派发接口（https://ws.lin-wen.com/mcp）的写工具返回 need_signature（云端服务端未开代签）时用：两步签名，签前逐项核对待签原文。服务端开启代签时写工具一步完成，无需本技能。
---

# Skill: remote-sign

## 步骤
1. **第一步（不带签名调用）**：需要两步签名的写工具/action 为 `dispatch_task`、`command(action="run")`、`task_manage(action="amend"|"reset_branch")`、`review(action="record"|"spawn")`、`message(action="post")`、`schedule(action="create")`、`remote_config`、`ship`；只读工具/action 一步返回。写工具返回 `need_signature`、`ts`（整数）、`sign_payload`（可读 JSON 或列表）、`summary` 与 `how`，此时尚未提交。
2. **逐项核对 `sign_payload` 原文**：核对工作区、任务号、指派对象、标题、`scope`、验证命令、合并分支头（40 位 SHA）；任一项不符立即停手不签并报告所有者。
3. **管道签名**（多段按顺序各签一次）：
   ```bash
   printf %s "$payload" | openssl dgst -sha256 -sign <(printf %s "$DEVSTACK_SIGNING_KEY" | base64 -d) | base64 -w0
   ```
   - `$payload` 原样传入不改空白不加换行；私钥仅经管道传递，绝不写文件、不进对话/任务/命令行参数。
4. **第二步（带 `ts` + `signature` 原样重调）**：参数必须与第一步完全一致，否则执行端验签失败；`ts` 超过 10 分钟须重走第一步。
5. **远程 `ship` 合并**：第二步发出签名 `【合并任务】` 由云端 `devstack repohost` 验签合并；查看返回 `receipt` / `ok` / `result`，回执未到时查 `tasks(action="get")` 的 `merge_commit`，切勿重复派发同一合并指令。

## 判据
- 每次签名前逐字段核对过 `sign_payload` 原文；会话输出与日志零私钥痕迹。
- 两步参数完全一致，签名列表与待签列表一一对应。

## 失败处理
- 待签内容不符：拒签并 `owner(action="notify")` 报告原文差异。
- `openssl` 读不出私钥：检查环境变量 `DEVSTACK_SIGNING_KEY`，报告所有者、不另找私钥。
- 第二步超时不确定是否成功：先 `tasks(action="get")` / `tasks(action="list")` 核实，再决定是否重试。
