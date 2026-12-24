#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -lt 2 ]; then
  echo "Usage: $0 <task-id> <prompt...>" >&2
  echo "Example: $0 CON-85 'Fix compile error in src-tauri/src/main.rs'" >&2
  echo "Set CODEX_BYPASS=1 to run without approvals and sandbox." >&2
  exit 1
fi

task_id="$1"
shift
prompt="$*"

if [[ ! "$task_id" =~ ^[A-Za-z0-9_-][A-Za-z0-9._-]*$ ]]; then
  echo "task-id must contain only [A-Za-z0-9._-] and must not start with '.'" >&2
  exit 1
fi

codex_args=(--json)
if [ "${CODEX_BYPASS:-0}" = "1" ]; then
  codex_args+=(--dangerously-bypass-approvals-and-sandbox)
fi

ts="$(date +%Y%m%d-%H%M%S)"
log_dir="logs/codex/${task_id}"
mkdir -p "$log_dir"
log_file="${log_dir}/${ts}.jsonl"

echo "task_id: ${task_id}"
echo "log: ${log_file}"
echo "prompt: ${prompt}"

codex exec "${codex_args[@]}" -- "$prompt" | tee "$log_file"
