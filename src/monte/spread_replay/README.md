# spread_replay

按 UTC 天增量归档 50 毫秒价格表，并对任意窗口计算价差回放报告。

## 命令

```bash
# 采集一个 UTC 日，写入 v1/<YYYY-MM-DD>/
PYTHONPATH=src python3 -m monte.spread_replay ingest \
  --date 2026-12-11 --root /root/spread_paper/replay

# 查询任意窗口；--out 写文本，--json 另写机器可读结果
PYTHONPATH=src python3 -m monte.spread_replay report \
  --start 2026-12-11T14:45:00Z --end 2026-12-12T02:29:50Z \
  --root /root/spread_paper/replay --out reports/cld0042.txt
```

## 存档目录

`<root>/v1/<YYYY-MM-DD>/<venue>/<COIN>.npz`，每天一个 `_SUCCESS.json` 标记；查询只拼日存档、不重采行情。
报告会在窗口起点前多读 70 分钟做滚动中位数预热，这段不产生交易。

## 口径

排名、常态修正、频率、费率与延迟的口径见仓库根 `devloop/plans/价差回放分析.md`。
成交价两腿都用每腿 1000 美元的 PriceForNotional（与真实吃单一致）：方向 1 入场
B.pfn_bid / A.pfn_ask、平仓 B.pfn_ask / A.pfn_bid，方向 2 对称；首档价只用于宽度过滤。
吃单费率与仓库模拟器 `crates/venues/src/fees.rs` 的永续档一致（如 CDC 4 bps、Lighter 2.8 bps），
两处改动要同步（测试会解析 fees.rs 锁住）。因此本报告不再与 CLD-0042/0044 的旧结果直接可比。
