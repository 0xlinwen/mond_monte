# 方向与架构 ARCHITECTURE

> 任务简报只给本文件的路径；它回答“要去哪、不去哪、哪些结构不能动”。
> 只有所有者或派发方能改（受保护路径）；执行者发现冲突时停手并标记 `blocked`。
>
> 模块依赖树与调用链地图由程序从源码实时 AST 动态派生；可用 `devstack arch map` / `devstack arch flow` 查询（不再维护静态 `architecture.json`）。

## 目标

一套 Rust + Python 算法做市与微观结构研究框架：行情录制、信号研究、队列精确回放仿真、影子实盘与实盘交易共用同一套 Rust 执行路径（`MarketDataEngine` / `SignalGraph` / `StrategyEngine`），Python 负责生成确定性配置、研究建模与盘后分析。

## 不做什么

- 不为仿真与实盘维护两套策略/信号代码：回放、仿真、影子盘与实盘共用同一套 Rust 核心。
- 不在仓库文档、代码、提交或 PR 中写入任何生产策略 ID、配置、钱包/账号或具体实盘事件。

## 结构与边界

| 目录/模块 | 负责什么 | 可以依赖 | 不可以依赖 |
| --- | --- | --- | --- |
| `crates/core`、`crates/config` | 领域基础类型与配置契约 | 标准库、基础依赖 | 交易所网络、前端 |
| `crates/market_data*`、`crates/feed`、`crates/venues` | CEX/DEX 行情录制、补采、标准化与交易所适配器 | core、config | 策略状态 |
| `crates/signals`、`crates/signal_sampling` | 微观结构信号图与离线采样 | core、market_data | 下单执行 |
| `crates/actors`、`crates/strategy`、`crates/engine`、`crates/execution`、`crates/runtime` | 策略状态机、执行引擎、风控与运行时主循环 | 上述核心 crate | 前端与研究脚本 |
| `crates/simulator`、`crates/post_trade`、`crates/live_viewer` | 队列仿真器、盘后分析与实时监控后端 | engine、signals、market_data | — |
| `src/monte/` | Python 配置生成、仿真封装、研究与分析工具 | Rust 二进制、Python 生态 | — |
| `apps/live-viewer/`、`apps/docs/`、`data-dashboard/` | 实时监控前端、文档站与数据看板 | 后端 API / 静态构建 | 策略引擎内部实现 |
| `scripts/`、`tests/` | 运维/研究脚本与 Rust/Python 回放夹具测试 | 被测模块 | 真实生产账号 |

## 不变量（任何任务都不能破坏）

- Markout 统一使用 `Microprice`（`exclude_own_orders: true`），严禁用 midpoint 替代。
- 合 PR 前顺序运行 `cargo test --workspace` 与 Python 单测（不可并行，避免争抢 Cargo `target/` 锁）。
- 改动信号或交易所解析器前须有充分的 signal sampling 夹具测试，改动后须逐项审阅 fixture diff。
