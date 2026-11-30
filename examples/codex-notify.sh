#!/usr/bin/env bash
# Codex notify hook example (L1)
# In ~/.codex/config.toml:
#   notify = ["bash", "/path/to/floating-note/examples/codex-notify.sh"]

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CTL="${FLOATNOTE_CTL:-node ${SCRIPT_DIR}/../cli/floatnote-ctl.mjs}"
PAYLOAD="${1:-}"
REPO_NAME="$(basename "$PWD" | tr -c 'a-zA-Z0-9_-' '-')"
SESSION_ID="${FLOATNOTE_SESSION_ID:-codex-${REPO_NAME}}"

STATE="done"
MSG="Codex 本轮任务已完成"

if [[ -n "$PAYLOAD" ]] && command -v node >/dev/null 2>&1; then
  PARSED="$(node -e '
    try {
      const data = JSON.parse(process.argv[1]);
      const type = String(data.type || "");
      const msg = String(data["last-assistant-message"] || data.message || "").replace(/[\r\n]+/g, " ").trim().slice(0, 100);
      const state = /approval|input|wait/i.test(type) ? "waiting" : /error|fail/i.test(type) ? "error" : "done";
      console.log(state + "\t" + (msg || "Codex 状态更新"));
    } catch {
      console.log("done\tCodex 本轮任务已完成");
    }
  ' "$PAYLOAD")"
  STATE="${PARSED%%$'\t'*}"
  MSG="${PARSED#*$'\t'}"
fi

# shellcheck disable=SC2086
$CTL set --id "$SESSION_ID" --agent codex --state "$STATE" --msg "$MSG"
