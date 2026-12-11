# 环境事实

> 这个代码仓库的运行环境。执行者靠它知道怎么构建、测试、启动；不知道的写“待补充”，不要猜。

| 项 | 值 |
| --- | --- |
| 平台 | （待补充） |
| 语言与版本 | （待补充） |
| 依赖安装 | （待补充：命令） |
| 静态检查 | （待定：按主语言装好 lint + 类型检查、实跑通过后写命令，如 `ruff check . && mypy .`；没有合适工具写“无（原因）”） |
| 测试 | （待补充：命令） |
| 启动 | （待补充：命令） |

## 静态检查默认建议

`devctl env check` 按仓库根的清单文件认语言；没登记会出现在派发方目录地图里。项目可以换工具，登记的命令为准。

| 清单文件 | lint | 类型检查 |
| --- | --- | --- |
| `pyproject.toml` / `requirements.txt` | ruff | mypy（或 pyright） |
| `tsconfig.json` | eslint | `tsc --noEmit` |
| `package.json`（无 tsconfig） | eslint | — |
| `go.mod` | `go vet` | staticcheck |
| `Cargo.toml` | `cargo clippy` | （编译器自带） |

新仓查全仓。存量仓：装的时候先全仓跑一遍，真 bug 修掉，风格类和误报记基线；之后 verify 查本次改动的文件（如 `ruff check $(git diff --name-only main -- '*.py')`，改到的文件存量问题连带修），类型检查按基线只拦新增，基线只减不增。

## 约定

- 任务状态的写入口：`devloop/bin/devctl`；生成物不手改。
