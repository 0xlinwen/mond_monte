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

## 按需读取与内存

`load_window` 只读窗口内各天的 `_SUCCESS.json`（校验版本与 layout，报错同 `load_day`）取得序列清单，
不读任何 npz。返回的 `Window.series` 是 `collections.abc.Mapping`：`__iter__` / `__len__` / `__contains__`
只看清单；`series[(venue, coin)]` 才读该序列在窗口各天的单个 npz，并按原有 `rows_for_offsets` 拼成整窗数组
（字段、dtype、NaN 与 valid=0 填充不变）。拼好的序列放进按字节封顶的 LRU 缓存，默认 512 MiB，
可用 `load_window(..., cache_bytes=...)` 调整，超出淘汰最久未用的。缺文件或行数不符仍在取值时抛 `ArchiveError`。

实测（CLD-0056，亚洲机，CLD-0042 窗口 2026-12-11T14:45:00Z .. 2026-12-12T02:29:50Z，9 所全量）：
`/usr/bin/time -v` 峰值 923,308 KiB（约 902 MiB），用时 9:27.04，退出码 0。

## 口径

排名、常态修正、频率、费率与延迟的口径见仓库根 `devloop/plans/价差回放分析.md`。
成交价两腿都用每腿 1000 美元的 PriceForNotional（与真实吃单一致）：方向 1 入场
B.pfn_bid / A.pfn_ask、平仓 B.pfn_ask / A.pfn_bid，方向 2 对称；首档价只用于宽度过滤。
吃单费率与仓库模拟器 `crates/venues/src/fees.rs` 的永续档一致（如 CDC 4 bps、Lighter 2.8 bps），
两处改动要同步（测试会解析 fees.rs 锁住）。因此本报告不再与 CLD-0042/0044 的旧结果直接可比。
