# 环境事实

> 这个代码仓库的运行环境。执行者靠它知道怎么构建、测试、启动；不知道的写“待补充”，不要猜。

| 项 | 值 |
| --- | --- |
| 平台 | macOS（所有者 Mac）；Linux 上同一组命令 |
| 语言与版本 | Python ≥3.10（本机 3.11.11）；Rust 1.95.0（`rust-toolchain.toml` 钉，rustup 自动装） |
| 依赖安装 | `python3 -m venv .venv && .venv/bin/pip install -r requirements-ci.txt mypy mypy-baseline`（Rust 依赖按 `Cargo.lock` 由 cargo 自动装） |
| 静态检查 | `V="$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")/.venv/bin"; "$V/ruff" check src tests scripts && cargo clippy --workspace --all-targets --locked -- -D warnings` |
| 类型基线检查 | `V="$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")/.venv/bin"; "$V/mypy" \| "$V/mypy-baseline" filter`（.venv 只建在主仓库根，worktree / 收尾 checkout 靠这条定位） |
| 测试 | `cargo test --workspace`，然后 `V="$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")/.venv/bin"; PYTHONPATH=src "$V/python" -m unittest discover -s tests`（顺序跑，不并行；macOS 上 test_book_imbalance_signal_sampling 有末位浮点差异，全量以 Linux CI 为准） |
| 启动 | （待补充） |

## 静态检查默认建议

`devstack env check` 按仓库根的清单文件认语言；没登记会出现在派发方目录地图里。项目可以换工具，登记的命令为准。

| 清单文件 | lint | 类型检查 |
| --- | --- | --- |
| `pyproject.toml` / `requirements.txt` | ruff | mypy（或 pyright） |
| `tsconfig.json` | eslint | `tsc --noEmit` |
| `package.json`（无 tsconfig） | eslint | — |
| `go.mod` | `go vet` | staticcheck |
| `Cargo.toml` | `cargo clippy` | （编译器自带） |

新仓查全仓。存量仓：装的时候先全仓跑一遍，真 bug 修掉，风格类和误报记基线；之后 verify 查本次改动的文件（如 `ruff check $(git diff --name-only main -- '*.py')`，改到的文件存量问题连带修），类型检查按基线只拦新增，基线只减不增。

## 约定

- 任务状态的写入口：`devstack` CLI / MCP（以云端 `devstack server` 为准）；生成物不手改。
