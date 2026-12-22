# WS Collector 60s Smoke Report

结论：已通过 WebSocket hello/snapshot 接入实时行情（未通过 SSH 拉行情），60 秒冒烟收到 113 条 snapshot、1 次 hello，无效消息 0 条，关键字段齐全，gzip 落盘 113 条，节奏与 500ms 推送一致。

## 冒烟实测
- 命令：python3 research/regime_lab/ws_live/collector.py --duration 60 --summary-json research/regime_lab/ws_live/out/ws_smoke_summary.json
- 运行时长：61.39 秒；连接数 1；重连 0 次；连接错误 0
- hello：1 次，symbols=['BTCUSDT']，windows=['1s', '5s', '15s', '60s']，push_ms=500
- snapshot：收到 113 条，有效 113 条，无效 0 条
- 节奏（同一连接相邻 snapshot 到达间隔）：count=112，median=516.0ms，mean=520.79ms，p95=613ms，min=273ms，max=775ms（服务端 push_ms=500）
- 心跳：发送 ping 5 次，收到 pong 5 次
- 过期检测：stale 无消息重连 0 次；tick_age_ms 最大 668ms，超阈值 snapshot 0 条；stale_trade_feed 告警 0 条
- 关键字段覆盖：校验覆盖 last_trade(price/size/side/event_ms/trade_ms/trade_id)、book(bid/ask/mid/microprice/spread_bps/imbalance_5/10/20/depth)、windows.1s/5s/15s/60s(trades/volume/ofi/ret/range/path/er/grid) 与 alerts；样本见 out/ws_smoke_sample.json，字段类型见 out/ws_snapshot_schema.json。

## gzip 落盘
- 目录：research/regime_lab/ws_live/data/（.gitignore 为 data/*，不入库）
- 文件：snapshots_20261222T142837Z.jsonl.gz；gzip 解压后 JSONL 113 行；压缩字节 39688
- 每条记录保留 snapshot 原字段（含 server_ms、server_utc、symbol、tick_age_ms、last_trade、book、windows、grid、alerts），并附加 collector 的 recv_ms / recv_utc。

## 采集器策略
- 连接：ws://46.250.225.193:8788/，通过 Authorization: Bearer <token> 鉴权（token 不放进 URL）。
- token 来源：优先环境变量 REGIME_WS_TOKEN；否则执行 ssh -o BatchMode=yes asia-server cat /opt/regime_lab_ws/token 仅在内存读取；不打印、不写盘、不写日志、不写仓库，错误文本对 token 做 redact。
- 校验：hello 检查 type/server_ms/symbols/push_ms/windows；snapshot 检查顶层、last_trade、book、grid 以及 1s/5s/15s/60s 窗口必需字段，非法消息跳过并计数。
- 落盘：gzip JSONL，每条写入后 flush；默认 900 秒轮转（--rotate-seconds），文件按 UTC 起始时间命名。
- 心跳：每 10 秒发送 ping 并计数 pong（--ping-seconds）。
- 断线重连：指数 backoff 1s→30s（--backoff-base/--backoff-max），收到 hello 后重置。
- 过期检测：超过 5 秒未收到消息则标记 stale 并断开重连（--stale-ms）；snapshot 的 tick_age_ms 超过 5 秒或带 stale_trade_feed 告警时计数。
- 结束条件：--duration 秒数、--max-messages 有效 snapshot 条数，或 Ctrl-C 优雅关闭文件。

## 冒烟样本与单测
- out/ws_smoke_sample.json：仅 hello 与前 2 条 snapshot 摘要，无凭证。
- 单测：PYTHONPATH=src python3 -m unittest tests.test_regime_ws_collector -v（协议解析、gzip 落盘与轮转、token 读取与错误脱敏）。
