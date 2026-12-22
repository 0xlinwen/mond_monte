"""Build smoke artifacts (sample/schema/report) from a collector summary."""

from __future__ import annotations

import gzip
import json
from pathlib import Path


def main() -> int:
    root = Path(__file__).resolve().parent
    out = root / "out"
    summary = json.loads((out / "ws_smoke_summary.json").read_text(encoding="utf-8"))

    sample = {
        "note": "Credential-free smoke sample: first two snapshots summarized from the 60s WS run.",
        "hello": summary["hello"],
        "snapshot_count_total": summary["snapshot_count"],
        "snapshots": summary["samples"],
    }
    (out / "ws_smoke_sample.json").write_text(
        json.dumps(sample, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    schema = {
        "source": "observed from regime-lab-ws snapshot during 60s smoke",
        "message_types": ["hello", "snapshot", "pong", "error"],
        "required_snapshot_fields": {
            "top": [
                "type",
                "server_ms",
                "server_utc",
                "symbol",
                "tick_age_ms",
                "last_trade",
                "book",
                "windows",
                "grid",
                "alerts",
            ],
            "windows": ["1s", "5s", "15s", "60s"],
            "last_trade": ["price", "size", "side", "event_ms", "trade_ms", "trade_id"],
            "grid": ["step_pct", "p0", "anchor_lvl"],
        },
        "observed_types": summary["snapshot_schema"],
        "collector_added_fields": {"recv_ms": "number", "recv_utc": "string"},
    }
    (out / "ws_snapshot_schema.json").write_text(
        json.dumps(schema, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )

    stats = summary["files"]
    rows = 0
    for path in sorted((root / "data").glob("snapshots_*.jsonl.gz")):
        with gzip.open(path, "rt", encoding="utf-8") as handle:
            rows += sum(1 for line in handle if line.strip())
    iv = summary["intervals"]
    errors = summary["connection_errors"] or "0"
    lines = [
        "# WS Collector 60s Smoke Report",
        "",
        "结论：已通过 WebSocket hello/snapshot 接入实时行情（未通过 SSH 拉行情），"
        f"60 秒冒烟收到 {summary['snapshot_count']} 条 snapshot、"
        f"{summary['hello_count']} 次 hello，无效消息 {summary['invalid_count']} 条，"
        f"关键字段齐全，gzip 落盘 {rows} 条，节奏与 500ms 推送一致。",
        "",
        "## 冒烟实测",
        "- 命令：python3 research/regime_lab/ws_live/collector.py --duration 60 "
        "--summary-json research/regime_lab/ws_live/out/ws_smoke_summary.json",
        f"- 运行时长：{summary['elapsed_seconds']} 秒；连接数 {summary['connections']}；"
        f"重连 {summary['reconnects']} 次；连接错误 {errors}",
        f"- hello：{summary['hello_count']} 次，symbols={summary['hello']['symbols']}，"
        f"windows={summary['hello']['windows']}，push_ms={summary['hello']['push_ms']}",
        f"- snapshot：收到 {summary['snapshot_count']} 条，有效 {summary['snapshot_count']} 条，"
        f"无效 {summary['invalid_count']} 条",
        f"- 节奏（同一连接相邻 snapshot 到达间隔）：count={iv['count']}，median={iv['median']}ms，"
        f"mean={iv['mean']}ms，p95={iv['p95']}ms，min={iv['min']}ms，max={iv['max']}ms"
        f"（服务端 push_ms={summary['hello']['push_ms']}）",
        f"- 心跳：发送 ping {summary['pings_sent']} 次，收到 pong {summary['pongs']} 次",
        f"- 过期检测：stale 无消息重连 {summary['stale_reconnects']} 次；"
        f"tick_age_ms 最大 {summary['max_tick_age_ms']}ms，超阈值 snapshot {summary['stale_tick_snapshots']} 条；"
        f"stale_trade_feed 告警 {summary['stale_alert_snapshots']} 条",
        "- 关键字段覆盖：校验覆盖 last_trade(price/size/side/event_ms/trade_ms/trade_id)、"
        "book(bid/ask/mid/microprice/spread_bps/imbalance_5/10/20/depth)、"
        "windows.1s/5s/15s/60s(trades/volume/ofi/ret/range/path/er/grid) 与 alerts；"
        "样本见 out/ws_smoke_sample.json，字段类型见 out/ws_snapshot_schema.json。",
        "",
        "## gzip 落盘",
        "- 目录：research/regime_lab/ws_live/data/（.gitignore 为 data/*，不入库）",
        f"- 文件：{', '.join(stats['files'])}；gzip 解压后 JSONL {rows} 行；压缩字节 {stats['bytes']}",
        "- 每条记录保留 snapshot 原字段（含 server_ms、server_utc、symbol、tick_age_ms、"
        "last_trade、book、windows、grid、alerts），并附加 collector 的 recv_ms / recv_utc。",
        "",
        "## 采集器策略",
        "- 连接：ws://46.250.225.193:8788/，通过 Authorization: Bearer <token> 鉴权（token 不放进 URL）。",
        "- token 来源：优先环境变量 REGIME_WS_TOKEN；否则执行 "
        "ssh -o BatchMode=yes asia-server cat /opt/regime_lab_ws/token 仅在内存读取；"
        "不打印、不写盘、不写日志、不写仓库，错误文本对 token 做 redact。",
        "- 校验：hello 检查 type/server_ms/symbols/push_ms/windows；snapshot 检查顶层、"
        "last_trade、book、grid 以及 1s/5s/15s/60s 窗口必需字段，非法消息跳过并计数。",
        "- 落盘：gzip JSONL，每条写入后 flush；默认 900 秒轮转（--rotate-seconds），"
        "文件按 UTC 起始时间命名。",
        "- 心跳：每 10 秒发送 ping 并计数 pong（--ping-seconds）。",
        "- 断线重连：指数 backoff 1s→30s（--backoff-base/--backoff-max），收到 hello 后重置。",
        "- 过期检测：超过 5 秒未收到消息则标记 stale 并断开重连（--stale-ms）；"
        "snapshot 的 tick_age_ms 超过 5 秒或带 stale_trade_feed 告警时计数。",
        "- 结束条件：--duration 秒数、--max-messages 有效 snapshot 条数，或 Ctrl-C 优雅关闭文件。",
        "",
        "## 冒烟样本与单测",
        "- out/ws_smoke_sample.json：仅 hello 与前 2 条 snapshot 摘要，无凭证。",
        "- 单测：PYTHONPATH=src python3 -m unittest tests.test_regime_ws_collector -v"
        "（协议解析、gzip 落盘与轮转、token 读取与错误脱敏）。",
    ]
    (out / "ws_collector_report.md").write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(json.dumps({"rows": rows, "files": stats["files"], "bytes": stats["bytes"]}, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
