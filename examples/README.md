# FloatNote Agent Status HUD 接入示例（Phase 1 MVP：L1 / L2）

Phase 1 仅通过本地 `status.d/*.json` 与 `floatnote-ctl` CLI 完成状态推送，无需启动任何常驻服务端或修改 `notes.txt`。

## 快速测试

```bash
# 写入状态
node cli/floatnote-ctl.mjs set --id claude-demo --agent claude --state waiting --msg "SQL 迁移脚本待确认"

# 查看当前状态
node cli/floatnote-ctl.mjs list

# 清除状态
node cli/floatnote-ctl.mjs clear --id claude-demo
```

如果已全局链接 `npm link`，也可以直接使用 `floatnote-ctl` 命令；如需指定自定义数据目录，可传入 `--data-dir <path>` 或设置环境变量 `FLOATNOTE_DATA_DIR`。

## L1：原生 Hook 接入

* **Claude Code**：参考 [`claude-code-hooks.json`](./claude-code-hooks.json)，将配置合并到 `~/.claude/settings.json`（或项目级 `.claude/settings.json`），把 `/path/to/floating-note` 替换为你本地仓库路径。
* **Codex**：参考 [`codex-notify.sh`](./codex-notify.sh)，在 `~/.codex/config.toml` 中配置 `notify = ["bash", "/path/to/floating-note/examples/codex-notify.sh"]`。

## L2：通用 Shell Wrapper 接入（pi / 任意 CLI Agent）

* **macOS / Linux / Git Bash**：
  ```bash
  ./examples/agent-wrap.sh pi pi-order -- pi "重构订单统计查询"
  ```
* **Windows PowerShell**：
  ```powershell
  .\examples\agent-wrap.ps1 -Agent pi -Id pi-order -Command { pi "重构订单统计查询" }
  ```
