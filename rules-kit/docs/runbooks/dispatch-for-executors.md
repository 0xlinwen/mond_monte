# 派发方运维与接入速查

> MCP 工具参数与 CLI 全量清单见 `rules-kit/base/commands.md`；状态机与签名协议见 `rules-kit/PROTOCOL.md`；派单与审查 SOP 见 `dispatch-and-watch` / `independent-review` Skill。

## 一、连接与环境变量
- 优先环境变量：`DEVSTACK_URL`、`DEVSTACK_TOKEN`、`DEVSTACK_WORKSPACE`、`DEVSTACK_SIGNING_KEY_FILE` / `DEVSTACK_SIGNING_KEY`、`DEVSTACK_OPS_WORKSPACE`、`DEVSTACK_REPOS`。
- 默认配置目录：`~/.config/devstack/`（`0600` 权限，含 `dispatch.env` / `device.env`、`bridge.json`、`trusted/`、`signing/`）。
- 未显式传 `workspace` 时，依次取 `DEVSTACK_WORKSPACE`、仓库根 `.devstack.json` 的 `workspace`。

## 二、通知与浏览器签名设备登记
- **账号级通知**：在面板「设置 → 通知」配置 Webhook，服务端 `owner(action="notify")` 与 `devstack report --send` 经该通道推送；执行端直发告警通过 `remote_config(action="lark_webhook")` 配置。
- **浏览器设备登记**：面板「设置 → 本浏览器」一键生成 RSA-2048 公钥上传并发起 `【申请登记】<设备名>`，经通知链接确认、本机 `devstack trust device <设备名>` 或 `remote_config(action="trust_device")` 生效；撤销用 `devstack trust remove` 或 `untrust_device`。

## 三、远程 HTTP MCP 与命令行直调
- 云端远程连接 `https://ws.lin-wen.com/mcp`（按 Bearer Token 角色开放 17 派发 / 12 只读 / 4 执行端工具）；服务端未开代签时按 `remote-sign` Skill 走两步签名。
- 无 MCP 客户端或需批量脚本调用时用 `devstack call`（共享同一套校验与自动签名）：
  ```bash
  devstack call --list
  devstack call tasks '{"action":"pending","workspace":"/acme/<repo>"}'
  devstack call dispatch_task --file task.json
  devstack call --batch tasks.json --parallel --concurrency 6
  ```

## 四、新项目首次接入与事件监听
- 新仓接入先跑 `devstack env check`，确认本机静态检查工具已安装并登记至 `knowledge/ENVIRONMENTS.md`；缺失工具先通知所有者。
- 有本机 shell 时挂单条 WS 长连 `devstack watch --workspace /acme/<repo> --alerts`；纯远程用 MCP `wait_event` 短等（≤30s，传 `cursor`+`skip`），严禁用 `schedule` 定时轮询替代 WS。
- 日常巡检与汇报：`devstack patrol`（含规则老化单行轻提示）、`devstack wip`、`devstack report --since 24h`、`devstack rules report --since 7d`。

## 五、新设备与本地派发方一次性初始化
```bash
# 1. 生成派发方 RSA-2048 密钥对（0600 目录）
devstack keygen --name mac --out ~/.config/devstack/signing

# 2. 在云端服务器签发令牌
devstack token issue --data /opt/devstack/data --agent mac --roles dispatch,audit --workspaces '/acme/*'

# 3. 执行端将派发方公钥加入本地信任名单
devstack trust add ~/.config/devstack/signing/mac.pub.pem --workspaces '/acme/*' --allow task,message,audit,schedule

# 4. 或用面板一次性配对码接入新执行设备
devstack pair --url https://ws.lin-wen.com --code <配对码>
```
