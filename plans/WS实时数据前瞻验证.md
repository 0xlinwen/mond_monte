# WS 实时数据前瞻验证

状态：进行中

## 目标

用 62 上已经部署的 `regime-lab-ws.service`（Binance USD-M BTCUSDT 逐笔+20档盘口，500ms推送）替代实时行情阶段的 SSH 原始文件拉取：持续落盘 WS snapshot，再用 1s/5s/15s/60s 窗口、盘口深度、OFI、大单、ER、grid 等字段做方向/风险/区间的前瞻记录和到期评分。历史 Avro 只留作离线基线，不再新拉。

## 参考

- 服务端协议：`/opt/regime_lab_ws/README.md`（hello / snapshot / pong；token 文件 `/opt/regime_lab_ws/token`，权限 600，不写进仓库或报告）。
- 本地客户端参考：`.agents/worktrees/dsh-95c7e253-bcae/research/regime_lab/ws_client.py`（读取 token 用 `--token-from-server` 或 `REGIME_WS_TOKEN`）。
- WS 字段：last_trade；book：bid/ask/mid/microprice/spread/imbalance_5/10/20/depth；windows.1s/5s/15s/60s：trades/volume/buy_volume/sell_volume/ofi/大单/ret/range/path/er/grid_fills/grid_net_drift/grid_purity；alerts。
- 已有历史离线结果：`research/regime_lab/tick_orderflow_break/`、`research/regime_lab/book_depth_risk/`（只作背景，尚未合并）。

## 依赖与并行

- 第 1 步 WS 采集/落盘/健康检查先做；第 2 步前瞻评分依赖第 1 步的 snapshot 记录，先不派。
- 接口：第 1 步产出 `research/regime_lab/ws_live/out/ws_snapshot_schema.json`、`out/ws_collector_report.md`、以及 `research/regime_lab/ws_live/data/` 下的压缩 snapshot 日志；第 2 步读这些文件和后续 WS snapshot 做到期评分。
- 所有新实时数据只用 WS；SSH 只在取 token 时使用，不用来拉行情。

## 步骤

- [ ] 1. WS 采集器与健康检查：连接 ws，token 从服务端读取且不落盘；连续收 hello/snapshot，保存压缩 snapshot，支持断线重连/过期检测/短时冒烟测试；改：research/regime_lab/ws_live/；依赖：无；实测：60秒冒烟有 hello+snapshot、500ms 节奏、关键字段齐全且无 token
- [ ] 2. WS 前瞻评分：用 snapshot 的滚动窗口/盘口字段，在固定时点记录未来5m/15m/1h方向偏斜和风险灯，期满用后续 snapshot 自动评分；改：research/regime_lab/ws_live/；依赖：第1步；实测：评分表/到期结果/无未来函数

## 已定的决定

- WS 只订阅 BTCUSDT USD-M；NVDA 无对应数据，不硬凑。
- token 只在内存/服务端文件；不得出现在仓库、报告、日志、命令输出。
- 历史 Avro 用于原先的离线验证，不再通过 SSH 拉新数据；实时数据链路统一 WS。
- 本轮只研究，不上实盘；任务结果不自动合并 main。

