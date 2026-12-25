# 通用协作协议（base/protocol）

- **唯一通信与状态中枢**：所有工作区、任务、审计、线程、随记、控制指令、定时计划与通知均由 `devstack server` 统一维护（标准信封 `{"id", "type", "data"}` → `{"id", "type": "result"|"error", "ok", "data"|"error"}`）。
- **每项目必配 GitHub 仓库**：无论软件开发、自动化脚本还是日常讨论/灵感库，均以 GitHub 仓库承载长期资产与版本历史。
- **规则区与私有区隔离**：
  - `AGENTS.md` 与 `rules-kit/` 为模板托管只读区（`rules-kit/.kit.json` 记录绑定的模板与 commit），由 `devstack rules sync` 统一刷新。
  - 仓库内其余项目文档与 `knowledge/` 为项目私有区，模板升级时永不覆盖。
- **规则回流机制**：在任意业务仓库沉淀出跨项目适用的规则/踩坑时，使用 `devstack rules promote` 自动脱敏、分配新编号并向模板库提交 PR，审核合并后同步至所有同模板仓库。
