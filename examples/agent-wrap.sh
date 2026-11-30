#!/usr/bin/env bash
# Generic CLI Agent Shell Wrapper (L2)
# Usage: ./examples/agent-wrap.sh <agent-name> <session-id> -- <command...>
# Example: ./examples/agent-wrap.sh pi pi-api -- pi "refactor auth middleware"

set -u

if [[ $# -lt 3 ]]; then
  echo "Usage: $0 <agent> <session-id> -- <command...>" >&2
  exit 2
fi

AGENT="$1"
SESSION_ID="$2"
shift 2
if [[ "${1:-}" == "--" ]]; then
  shift
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CTL="${FLOATNOTE_CTL:-node ${SCRIPT_DIR}/../cli/floatnote-ctl.mjs}"
CMD_PREVIEW="$*"

# shellcheck disable=SC2086
$CTL set --id "$SESSION_ID" --agent "$AGENT" --state running --msg "运行中: ${CMD_PREVIEW:0:80}" || true

"$@"
EXIT_CODE=$?

if [[ $EXIT_CODE -eq 0 ]]; then
  # shellcheck disable=SC2086
  $CTL set --id "$SESSION_ID" --agent "$AGENT" --state done --msg "已完成: ${CMD_PREVIEW:0:80}" || true
else
  # shellcheck disable=SC2086
  $CTL set --id "$SESSION_ID" --agent "$AGENT" --state error --msg "异常退出 (${EXIT_CODE}): ${CMD_PREVIEW:0:70}" || true
fi

exit "$EXIT_CODE"
